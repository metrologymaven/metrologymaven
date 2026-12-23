//! Acceptance tests of SCAN.CMP.EXTR and of SCAN.CMP.LABEL on fields.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod synth;
use fid_canon::CValue as V;
use fid_geo_types::Mesh;
use fid_scan_cmd::{Element, Project};
use fid_uuid::Uuid;
use synth::*;

const N: usize = 201;
const CELL: f64 = 0.001;

/// A 200 x 200 mm grid of 1 mm cells with height `z(x, y)`.
fn grid(z: impl Fn(f64, f64) -> f64) -> Mesh {
    let mut points = Vec::new();
    let mut triangles = Vec::new();
    for j in 0..N {
        for i in 0..N {
            let (x, y) = (i as f64 * CELL, j as f64 * CELL);
            points.push([x, y, z(x, y)]);
            if i + 1 < N && j + 1 < N {
                let a = (j * N + i) as u64;
                triangles.extend([[a, a + 1, a + N as u64 + 1], [a, a + N as u64 + 1, a + N as u64]]);
            }
        }
    }
    Mesh::from_points(FRAME, &points, &triangles).unwrap()
}

/// Centre in cells and height in metres.
const BUMPS: [([usize; 2], f64); 5] =
    [([50, 50], 3e-4), ([150, 50], 2e-4), ([50, 150], 1e-4), ([150, 150], -2.5e-4), ([100, 100], -1.5e-4)];

/// Gaussian bumps, cut off at 9 mm so that no tail counts as an extreme of its own.
fn height(x: f64, y: f64) -> f64 {
    let one = |([i, j], h): &([usize; 2], f64)| {
        let r2 = (x - *i as f64 * CELL).powi(2) + (y - *j as f64 * CELL).powi(2);
        if r2 < 0.009 * 0.009 {
            h * (-r2 / (2. * 0.003 * 0.003)).exp()
        } else {
            0.
        }
    };
    BUMPS.iter().map(one).sum()
}
fn bumps(scale: f64) -> Mesh {
    grid(|x, y| scale * height(x, y))
}
fn start() -> Project {
    let mut p = Project::default();
    p.elements.insert(id(1), mesh(bumps(1.)));
    p.elements.insert(id(2), mesh(grid(|_, _| 0.)));
    let mask = |ci: usize, cj: usize| {
        (0..N * N).map(|k| (k % N).abs_diff(ci) < 15 && (k / N).abs_diff(cj) < 15).collect::<Vec<_>>()
    };
    select(&mut p, 10, id(1), mask(150, 50));
    p
}
fn field_of(p: &mut Project) -> Uuid {
    let line =
        format!("compare surface-actual --actual {} --reference {} --method normal --max-distance 2mm", id(1), id(2));
    cli(p, &line).unwrap().0[0]
}
fn rows(report: &V, side: &str) -> Vec<(usize, f64)> {
    list(field(report, side)).iter().map(|e| (num(field(e, "index")) as usize, num(field(e, "value")))).collect()
}
fn at(cell: [usize; 2]) -> usize {
    cell[1] * N + cell[0]
}

#[test]
fn the_extremes_are_the_bumps_and_dents_in_order() {
    let mut p = start();
    let f = field_of(&mut p);
    let line = format!("compare extreme-search --field {f} --count 3 --separation 0.01 --json");
    let (made, report) = cli(&mut p, &line).unwrap();
    let index = |v: Vec<(usize, f64)>| v.iter().map(|e| e.0).collect::<Vec<_>>();
    let Element::Field { field: values, .. } = &p.elements[&f] else { panic!() };
    for (side, want) in [("positive", &BUMPS[..3]), ("negative", &BUMPS[3..])] {
        assert_eq!(index(rows(&report, side)), want.iter().map(|b| at(b.0)).collect::<Vec<_>>());
        for ((i, v), (cell, h)) in rows(&report, side).iter().zip(want) {
            assert!((v - h).abs() < 1e-7);
            assert_eq!(values.value(*i).unwrap().to_bits(), v.to_bits());
            let e = &list(field(&report, side))[want.iter().position(|w| w.0 == *cell).unwrap()];
            assert_eq!(num(&list(field(e, "position"))[0]), cell[0] as f64 * CELL);
        }
    }
    let short = field(&report, "shortfall");
    assert_eq!((num(field(short, "positive")), num(field(short, "negative"))), (0., 1.));
    assert_eq!(string(field(&report, "field_digest")), p.elements[&f].digest().as_str());

    // Without a separation all three are on the highest bump.
    let (_, close) = cli(&mut p, &format!("compare extreme-search --field {f} --count 3 --separation 0")).unwrap();
    for (i, v) in rows(&close, "positive") {
        assert!((i % N).abs_diff(50) <= 1 && (i / N).abs_diff(50) <= 1 && v > 2.7e-4);
    }
    // Four neighbours are equally high up to rounding; equal values come lowest row first.
    let (_, tied) = cli(&mut p, &format!("compare extreme-search --field {f} --count 40 --separation 0")).unwrap();
    for w in rows(&tied, "positive").windows(2) {
        assert!(w[0].1 > w[1].1 || (w[0].1 == w[1].1 && w[0].0 < w[1].0));
    }
    let line = format!("compare extreme-search --field {f} --count 2 --separation 0.02 --selection {}", id(10));
    let (_, one) = cli(&mut p, &line).unwrap();
    assert_eq!(index(rows(&one, "positive")), [at([150, 50])]);
    assert!(rows(&one, "negative").is_empty());
    let n = p.journal.len();
    for bad in ["--count 0 --separation 0", "--count 1001 --separation 0", "--count 1 --separation -1"] {
        assert_eq!(
            cli(&mut p, &format!("compare extreme-search --field {f} {bad}")).unwrap_err().code,
            "scan.cmp.invalid_parameter"
        );
    }
    let line = format!("compare extreme-search --field {} --count 1 --separation 0", id(1));
    assert_eq!(cli(&mut p, &line).unwrap_err().code, "scan.cmp.field_not_found");
    assert_eq!(p.journal.len(), n);
    assert!(matches!(&p.elements[&made[0]], Element::Record(r) if r.kind == "extremes" && r.source == f));
    replays(&p, start());
}

#[test]
fn labels_copy_field_values_and_follow_their_field() {
    let mut p = start();
    let f = field_of(&mut p);
    let line = format!("compare point-add-label --source {f} --at 0.0502,0.0499,0.0003 --snap 0.0005 --json");
    let (label, report) = cli(&mut p, &line).unwrap();
    let Element::Field { field: values, .. } = &p.elements[&f] else { panic!() };
    let want = values.value(at([50, 50])).unwrap();
    assert_eq!(num(field(&report, "value")).to_bits(), want.to_bits());
    assert_eq!(num(field(&report, "point")) as usize, at([50, 50]));
    assert_eq!(string(field(&report, "source_digest")), p.elements[&f].digest().as_str());
    let line = format!("compare point-add-label --source {f} --at 0.05,0.05,0.0053 --snap 0.0005");
    let (_, far) = cli(&mut p, &line).unwrap();
    assert_eq!((string(field(&far, "status")), field(&far, "value")), ("NO_MATCH", &V::Null));
    // What a drawing reads. A label without a value has none, not zero.
    let shown: Vec<_> = p.labels().collect();
    assert_eq!(shown.len(), 2);
    assert!(p.label(f).is_none() && p.label(id(77)).is_none());
    let drawn = p.label(label[0]).unwrap();
    // It stands at the point that was read, and the element keeps what was asked for.
    let sample = bumps(1.).vertex(at([50, 50]) as u64).unwrap();
    assert_eq!((drawn.anchor, drawn.frame, drawn.value), (sample, FRAME, Some(want)));
    let asked = [0.0502, 0.0499, 0.0003];
    assert_eq!(field(&report, "asked_at_m"), &V::Arr(asked.map(V::Num).to_vec()));
    let away = asked.iter().zip(sample).map(|(a, b)| (a - b).powi(2)).sum::<f64>().sqrt();
    assert_eq!(num(field(&report, "asked_distance_m")), away);
    assert_eq!(field(&far, "asked_distance_m"), &V::Null);
    assert_eq!((drawn.quantity.as_str(), drawn.source, drawn.source_digest), ("deviation", f, p.elements[&f].digest()));
    assert_eq!((drawn.edge_limited, drawn.note), (false, None));
    // A field has no decision, and a label of a field that is gone says so.
    assert!(!drawn.stale && drawn.judged.is_none());
    let mut without = p.clone();
    without.elements.remove(&f);
    assert!(without.label(label[0]).unwrap().stale);
    assert!(shown.iter().any(|(_, l)| l.value.is_none() && l.anchor == [0.05, 0.05, 0.0053]));
    // Halfway between two points the lower index is read.
    let line = format!("compare point-add-label --source {f} --at 0.0005,0,0");
    let (_, tie) = cli(&mut p, &line).unwrap();
    assert_eq!(num(field(&tie, "point")) as usize, at([0, 0]));

    let line = format!("compare extreme-search --field {f} --count 3 --separation 0.01");
    let (found, report) = cli(&mut p, &line).unwrap();
    let (made, _) = cli(&mut p, &format!("compare point-add-labels-extremes --extremes {}", found[0])).unwrap();
    let want: Vec<_> = rows(&report, "positive").into_iter().chain(rows(&report, "negative")).collect();
    assert_eq!((made.len(), want.len()), (5, 5));
    for (key, (i, v)) in made.iter().zip(&want) {
        let Element::Record(r) = &p.elements[key] else { panic!() };
        assert_eq!((num(r.get("point").unwrap()) as usize, num(r.get("value").unwrap())), (*i, *v));
        assert_eq!(num(&list(r.get("anchor").unwrap())[0]), (i % N) as f64 * CELL);
    }
    replays(&p, start());

    // A new scan with bumps half as high: the field, then the label.
    p.replace_input(id(1), mesh(bumps(0.5))).unwrap();
    let Element::Record(r) = &p.elements[&label[0]] else { panic!() };
    assert!((num(r.get("value").unwrap()) - 1.5e-4).abs() < 1e-7);
    assert_eq!(string(r.get("source_digest").unwrap()), p.elements[&f].digest().as_str());
}

/// AC-4 asks for 3 + 3: a sixth bump gives the third dent.
#[test]
fn six_extremes_give_six_labels() {
    let mut p = start();
    let extra = grid(|x, y| height(x, y) - if (x - 0.1).hypot(y - 0.02) < 0.004 { 5e-5 } else { 0. });
    p.elements.insert(id(1), mesh(extra));
    let f = field_of(&mut p);
    let found = cli(&mut p, &format!("compare extreme-search --field {f} --count 3 --separation 0.01")).unwrap().0[0];
    let (made, report) = cli(&mut p, &format!("compare point-add-labels-extremes --extremes {found}")).unwrap();
    assert_eq!((made.len(), num(field(&report, "labels"))), (6, 6.));
    for (row, k) in list(field(&report, "placed")).iter().zip(&made) {
        let label = p.label(*k).unwrap();
        assert_eq!(Some(num(field(row, "value"))), label.value);
        assert_eq!(list(field(row, "anchor")).iter().map(num).collect::<Vec<_>>(), label.anchor);
    }
    assert_eq!(list(field(&report, "placed")).len(), 6);
    // The comparison says its smallest and largest value, and the bands do without one number for each point.
    let line = format!(
        "compare surface-cad --actual {} --nominal {} --method shortest --max-distance 0.002 --max-angle 0.5",
        id(1),
        id(5)
    );
    let copy = p.elements[&id(1)].clone();
    p.elements.insert(id(5), copy);
    let (own, report) = cli(&mut p, &line).unwrap();
    let itself = line.replace(&id(5).to_string(), &id(1).to_string());
    assert!(cli(&mut p, &itself).unwrap_err().detail.contains("the same element"));
    for k in ["min", "max", "mean"] {
        assert!(num(field(&report, k)).abs() < 1e-12, "{k}");
    }
    let own = own[0].to_string();
    let bands = ["--field", own.as_str(), "--bands", "-0.0001,0.0001", "--no-summary-only"];
    let mut bin = |n: usize| p.invoke_cli("compare", "surface-bin", &bands[..n]).unwrap();
    let (V::Obj(mut whole), short) = (bin(5), bin(4)) else { panic!() };
    assert!(whole.remove("bins").is_some());
    assert_eq!(V::Obj(whole), short);
    let values: Vec<f64> = made.iter().map(|k| p.label(*k).unwrap().value.unwrap()).collect();
    assert_eq!(values.iter().filter(|v| **v > 0.).count(), 3);
    // Of a thickness as well, with its own name.
    let line = format!("compare thickness-wall --source {} --max-thickness 5mm", id(1));
    let wall = cli(&mut p, &line).unwrap().0[0];
    let of = cli(&mut p, &format!("compare point-add-label --source {wall} --at 0.1,0.1,0 --snap 2mm")).unwrap().0[0];
    let l = p.label(of).unwrap();
    assert_eq!((l.quantity.as_str(), l.frame, l.source), ("thickness", FRAME, wall));
}
