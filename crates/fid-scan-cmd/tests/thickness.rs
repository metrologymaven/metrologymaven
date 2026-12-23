//! Acceptance tests of SCAN.THK.TFIELD, RAY, SPHERE and MAT through the commands.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod synth;
use fid_canon::CValue as V;
use fid_geo_frame::Rigid;
use fid_geo_types::FrameRef;
use fid_scan_cmd::{Element, Project};
use fid_scan_cmp::DevStatus;
use fid_scan_thk::ThicknessField;
use fid_uuid::Uuid;
use std::f64::consts::TAU;
use synth::*;

const PLATE: u128 = 1;
const TOP: u128 = 20;

/// The stepped plate, seed 59, with a selection of the inner vertices of its top. A vertex on the
/// rim lies on two faces and has no single thickness.
fn plate() -> Project {
    let (m, tops) = step_plate(59, STEPS, |_, _| false);
    let mask = (0..m.vertex_count())
        .map(|i| {
            let p = m.vertex(i).unwrap();
            (i as usize) < tops && p[1] > 1e-9 && p[1] < DEPTH - 1e-9 && p[0] > 1e-9 && p[0] < 3. * WIDTH - 1e-9
        })
        .collect();
    let mut p = Project::default();
    p.elements.insert(id(PLATE), mesh(m));
    select(&mut p, TOP, id(PLATE), mask);
    p
}
fn thickness(p: &Project, id: Uuid) -> &ThicknessField {
    let Element::Thickness { field, .. } = &p.elements[&id] else { panic!() };
    field
}
fn vertices(p: &Project, id: Uuid) -> Vec<[f64; 3]> {
    let m = p.mesh(id).unwrap();
    (0..m.mesh().vertex_count()).map(|i| m.mesh().vertex(i).unwrap()).collect()
}

/// Every selected vertex at least `margin` from a step has the thickness of its region, or none above
/// `max`. Next to the outer rim of the plate a ball reaches the side before the bottom, so there its
/// vertices are not checked here (`no_ball_reports_the_mesh_size_at_a_sharp_edge` has the values); a
/// ray is right up to the rim. Returns how many were checked.
fn check_steps(p: &Project, field: &ThicknessField, margin: f64, max: f64, ball: bool) -> [usize; 3] {
    let mut seen = [0; 3];
    for (i, q) in vertices(p, id(PLATE)).iter().enumerate() {
        if !p.selections[&id(TOP)].mask[i] {
            assert_eq!(field.status(i), Some(DevStatus::Excluded));
            continue;
        }
        let rim = q[0].min(3. * WIDTH - q[0]).min(q[1]).min(DEPTH - q[1]);
        if from_step(q[0]) < margin || (ball && rim < margin) {
            continue;
        }
        let k = region(q[0]);
        seen[k] += 1;
        if STEPS[k] > max {
            assert_eq!(field.status(i), Some(DevStatus::NoMatch), "{q:?}");
            assert_eq!(field.value(i), None);
        } else {
            let t = field.value(i).unwrap_or_else(|| panic!("no thickness at {q:?}"));
            assert!((t - STEPS[k]).abs() <= 1e-6, "{t} at {q:?}");
        }
    }
    assert!(seen.iter().all(|n| *n > 200), "{seen:?}");
    seen
}

#[test]
fn rays_and_spheres_measure_the_stepped_plate() {
    let mut p = plate();
    let before = p.elements[&id(PLATE)].digest();
    for (method, margin, thin, angle) in [("ray", 0.002, 0.0035), ("sphere", 0.003, 0.0025)]
        .map(|(m, a, b)| (m, a, b, if m == "ray" { "--max-angle 0.35" } else { "" }))
    {
        for max in [0.01, thin] {
            let line = format!(
                "compare thickness-wall --source {} --method {method} --max-thickness {max} {angle} \
                 --selection {} --json",
                id(PLATE),
                id(TOP)
            );
            let (made, report) = cli(&mut p, &line).unwrap();
            check_steps(&p, thickness(&p, made[0]), margin, max, method == "sphere");
            assert_eq!(string(field(&report, "definition")), format!("thk.{method}.v1"));
            let prov = String::from_utf8(thickness(&p, made[0]).provenance_json().to_vec()).unwrap();
            assert!(prov.contains(before.as_str()) && prov.contains(&format!("scan.thk.{method}@1.0.0")), "{prov}");
        }
    }
    assert_eq!(p.elements[&id(PLATE)].digest(), before);
    // Replayed on 16 threads.
    replays(&p, Project { threads: 16, ..plate() });
}

/// Options that only the other method uses are refused, not ignored.
#[test]
fn the_ball_takes_no_ray_options() {
    let mut p = plate();
    for option in ["--max-angle 0.35", "--corridor 0.2mm"] {
        let line =
            format!("compare thickness-wall --source {} --method sphere --max-thickness 0.01 {option}", id(PLATE));
        assert_eq!(cli(&mut p, &line).unwrap_err().code, "scan.thk.bad_parameter");
    }
    assert!(p.journal.is_empty());
    // The thinnest wall of the whole plate is found although the plate has edges.
    let line = format!("compare thickness-wall --source {} --method sphere --max-thickness 0.01", id(PLATE));
    let (made, report) = cli(&mut p, &line).unwrap();
    assert!((num(field(&report, "min")) - 0.002).abs() < 1e-6, "{report:?}");
    let marked = num(field(&report, "edge_limited"));
    assert!(marked > 0. && num(field(&report, "min_with_edges")) <= num(field(&report, "min")), "{report:?}");
    // Whoever looks for the thinnest wall is told of the points beside the edges.
    let said = string(field(&report, "statistics_of"));
    let [valid, lost] = ["valid", "no_match"].map(|k| num(field(&report, k)));
    let start = format!("the smallest, largest and mean value are of {valid} of {} points. ", valid + lost + marked);
    assert!(said.starts_with(&start), "{said}");
    let floor = (num(field(&report, "min_with_edges")) * 1e5).floor() / 100.;
    let beside = format!(
        "{marked} lie beside an edge, where the ball rests on the next face, and are left out: the thinnest place of \
         the wall can be there, but not thinner than {floor:.2} mm,"
    );
    assert!(said.contains(&beside), "{said}");
    // The table by regions says the same.
    let table = format!("compare thickness-stats --field {} --min 0.001 --max 0.005", made[0]);
    let (_, rows) = cli(&mut p.clone(), &table).unwrap();
    assert_eq!(string(field(&list(field(&rows, "regions"))[0], "statistics_of")), said);
    let f = thickness(&p, made[0]).clone();
    assert_eq!(f.edge_limited().iter().filter(|m| **m).count() as f64, marked);
    // A colour map has them in a class of their own.
    let flags = format!("--field {} --bands 0.0025,0.0035 --no-summary-only", made[0]);
    let bins = p.invoke_cli("compare", "surface-bin", &flags.split(' ').collect::<Vec<_>>()).unwrap();
    assert_eq!(num(field(&bins, "edge_limited_count")), marked);
    for (i, bin) in list(field(&bins, "bins")).iter().enumerate() {
        assert_eq!(num(bin) == f64::from(fid_scan_cmp::band::EDGE_LIMITED), f.is_edge_limited(i));
    }
    replays(&p, plate());
}

#[test]
fn a_ray_that_meets_a_filled_hole_has_no_thickness() {
    // One thickness, so that every edge of the mesh but those of the hole has two triangles.
    // The four by four cells from 28 to 32 mm and 13 to 17 mm, by their lower corner.
    let open = |x: f64, y: f64| (0.0275..0.0315).contains(&x) && (0.0125..0.0165).contains(&y);
    let (m, tops) = step_plate(59, [0.003; 3], open);
    let mut p = Project::default();
    p.elements.insert(id(PLATE), mesh(m));
    let line = format!("mesh fill-holes --mesh {} --max-perimeter 0.03", id(PLATE));
    let (filled, report) = cli(&mut p, &line).unwrap();
    assert_eq!(list(field(&report, "holes")).len(), 1);
    let (made, _) =
        cli(&mut p, &format!("compare thickness-wall --source {} --max-thickness 0.01", filled[0])).unwrap();
    let field = thickness(&p, made[0]);
    let mut over = 0;
    for (i, q) in vertices(&p, filled[0]).iter().enumerate().take(tops) {
        let inside = |m: f64| q[0] > 0.028 + m && q[0] < 0.032 - m && q[1] > 0.013 + m && q[1] < 0.017 - m;
        let rim = q[0].min(3. * WIDTH - q[0]).min(q[1]).min(DEPTH - q[1]);
        if inside(5e-4) {
            over += 1;
            assert_eq!(field.status(i), Some(DevStatus::NoMatch), "{q:?}");
        } else if !inside(-5e-4) && rim > 1e-3 {
            assert!((field.value(i).unwrap() - 0.003).abs() < 1e-9);
        }
    }
    assert!(over >= 4, "{over}");
}

#[test]
fn a_tube_cloud_is_measured_through_a_corridor_and_needs_normals() {
    let mut rng = Rng(61);
    let (mut points, mut normals) = (Vec::new(), Vec::new());
    for i in 0..60_000 {
        let (a, z) = (TAU * rng.uniform(), 0.006 * rng.uniform());
        let (r, side) = if i % 2 == 0 { (0.01, 1.) } else { (0.0085, -1.) };
        points.push([r * a.cos(), r * a.sin(), z]);
        normals.push([side * a.cos(), side * a.sin(), 0.]);
    }
    let mut p = Project::default();
    p.elements.insert(id(1), oriented(&points, &normals));
    p.elements.insert(id(2), cloud(&points));
    let line = |k: u128| format!("compare thickness-wall --source {} --max-thickness 4mm --corridor 0.2mm", id(k));
    let made = cli(&mut p, &line(1)).unwrap().0[0];
    let mut t: Vec<f64> = (0..points.len()).filter_map(|i| thickness(&p, made).value(i)).collect();
    assert!(t.len() > points.len() * 9 / 10);
    t.sort_by(f64::total_cmp);
    assert!((t[t.len() / 2] - 0.0015).abs() <= 2e-5, "{}", t[t.len() / 2]);
    let n = p.journal.len();
    assert_eq!(cli(&mut p, &line(2)).unwrap_err().code, "scan.thk.no_normals");
    let bare = format!("compare thickness-wall --source {} --max-thickness 4mm", id(1));
    assert_eq!(cli(&mut p, &bare).unwrap_err().code, "scan.thk.bad_parameter");
    assert_eq!(p.journal.len(), n);
}

/// Limits split the plate by region; the whole field and each region have the exact statistics.
#[test]
fn statistics_classify_the_regions() {
    let mut p = plate();
    let all = vertices(&p, id(PLATE));
    let pick = |p: &Project, want: &dyn Fn(&[f64; 3]) -> bool| -> Vec<bool> {
        all.iter().zip(&p.selections[&id(TOP)].mask).map(|(q, top)| *top && from_step(q[0]) > 1e-9 && want(q)).collect()
    };
    let inner = pick(&p, &|_| true);
    let counts = [0, 1, 2].map(|k| {
        let mask = pick(&p, &|q| region(q[0]) == k);
        let n = mask.iter().filter(|m| **m).count();
        select(&mut p, 30 + k as u128, id(PLATE), mask);
        n as f64
    });
    select(&mut p, 40, id(PLATE), inner);
    let wall = format!("compare thickness-wall --source {} --max-thickness 0.01 --selection {}", id(PLATE), id(40));
    let field_id = cli(&mut p, &wall).unwrap().0[0];
    let line = format!(
        "compare thickness-stats --field {field_id} --min 0.0025 --max 0.0035 --regions {} {} {} --json",
        id(30),
        id(31),
        id(32)
    );
    let (made, report) = cli(&mut p, &line).unwrap();
    let rows = list(field(&report, "regions"));
    let count = |row: &V| ["below", "within", "above"].map(|k| num(field(row, k)));
    assert_eq!(count(&rows[0]), counts);
    for k in 0..3 {
        let mut want = [0.; 3];
        want[k] = counts[k];
        assert_eq!(count(&rows[k + 1]), want);
        for key in ["min", "max", "mean"] {
            assert!((num(field(&rows[k + 1], key)) - STEPS[k]).abs() <= 1e-12, "{key} of region {k}");
        }
    }
    let Element::Record(r) = &p.elements[&made[0]] else { panic!() };
    assert_eq!((r.kind, r.source), ("thickness_stats", field_id));
    let n = p.journal.len();
    let bad = format!("compare thickness-stats --field {field_id} --min 0.0035 --max 0.0025");
    assert_eq!(cli(&mut p, &bad).unwrap_err().code, "scan.thk.bad_limits");
    select(&mut p, 41, field_id, vec![true]);
    let stale = format!("compare thickness-stats --field {field_id} --min 0 --max 1 --regions {}", id(41));
    assert_eq!(cli(&mut p, &stale).unwrap_err().code, "geo.selection.stale");
    assert_eq!(p.journal.len(), n);
    // A thickness field takes colour bands like a deviation field.
    let bins = format!("compare surface-bin --field {field_id} --bands 0.0025,0.0035");
    let out = p.invoke_cli("compare", "surface-bin", &bins.split(' ').skip(2).collect::<Vec<_>>()).unwrap();
    assert_eq!([0, 1, 2].map(|k| num(field(&list(field(&out, "summary"))[k], "count"))), counts);
    let mut fresh = plate();
    fresh.selections = p.selections.clone();
    replays(&p, fresh);
}

const CAD: u128 = 2;
const ALIGNED: u128 = 3;
const BOTTOM: u128 = 21;

/// The top of the plate as a cloud with 5 um noise, seed 67, over the plate's body.
fn one_sided(lift: f64) -> (Project, Vec<[f64; 3]>) {
    let mut rng = Rng(67);
    let points: Vec<[f64; 3]> = (0..30_000)
        .map(|_| {
            let (x, y) = (3. * WIDTH * rng.uniform(), DEPTH * rng.uniform());
            [x, y, STEPS[region(x)] + 5e-6 * rng.normal() + lift]
        })
        .collect();
    let up = vec![[0., 0., 1.]; points.len()];
    let mut p = Project::default();
    p.elements.insert(id(1), oriented(&points, &up));
    let body = step_plate_body();
    let faces = body.faces().len();
    p.elements.insert(id(CAD), Element::Cad { body: Box::new(body), frame: FRAME });
    p.elements.insert(id(ALIGNED), Element::Alignment { from: FRAME, to: FRAME, pose: Rigid::IDENTITY });
    let mask = move |last: usize| (0..faces).map(|f| f < last).collect::<Vec<bool>>();
    select(&mut p, BOTTOM, id(CAD), mask(3));
    select(&mut p, BOTTOM + 1, id(CAD), mask(2));
    (p, points)
}
fn material(faces: u128) -> String {
    format!(
        "compare thickness-material --source {} --opposite-faces {} --alignment {} --method normal \
         --max-thickness 0.01 --json",
        id(1),
        id(faces),
        id(ALIGNED)
    )
}

#[test]
fn material_thickness_from_one_side() {
    for lift in [0., 5e-5] {
        let (mut p, points) = one_sided(lift);
        let made = cli(&mut p, &material(BOTTOM)).unwrap().0[0];
        let t = thickness(&p, made);
        for (k, step) in STEPS.into_iter().enumerate() {
            let v: Vec<f64> =
                (0..points.len()).filter(|&i| region(points[i][0]) == k).map(|i| t.value(i).unwrap()).collect();
            let mean = v.iter().sum::<f64>() / v.len() as f64;
            assert!((mean - step - lift).abs() <= 6e-6, "{mean}");
        }
        assert!(t.provenance().alignment.is_some());
        assert_eq!(t.provenance().definition.id(), "thk.material.v1");
        // Without the bottom of the 4 mm region its points have nothing on the other side.
        let made = cli(&mut p, &material(BOTTOM + 1)).unwrap().0[0];
        let t = thickness(&p, made);
        for (i, q) in points.iter().enumerate() {
            let status = if region(q[0]) == 2 { DevStatus::NoMatch } else { DevStatus::Valid };
            assert_eq!(t.status(i), Some(status), "{q:?}");
        }
        replays(&p, one_sided(lift).0);
    }
}

#[test]
fn material_thickness_refuses_another_frame_and_a_stale_selection() {
    let (mut p, _) = one_sided(0.);
    let other = FrameRef::from_bytes([2; 16]);
    p.elements.insert(id(ALIGNED), Element::Alignment { from: other, to: FRAME, pose: Rigid::IDENTITY });
    assert_eq!(cli(&mut p, &material(BOTTOM)).unwrap_err().code, "geo.frame.mismatch");
    p.elements.insert(id(ALIGNED), Element::Alignment { from: FRAME, to: FRAME, pose: Rigid::IDENTITY });
    p.selections.get_mut(&id(BOTTOM)).unwrap().digest = fid_types::Digest::TOMBSTONE;
    assert_eq!(cli(&mut p, &material(BOTTOM)).unwrap_err().code, "geo.selection.stale");
    assert!(p.journal.is_empty());
}

/// The same measurement on a plate turned in space: every point reports its own height, exactly.
#[test]
fn material_thickness_of_a_turned_plate() {
    let mut rng = Rng(68);
    let flat: Vec<[f64; 3]> = (0..5000)
        .map(|_| {
            let (x, y) = (3. * WIDTH * rng.uniform(), DEPTH * rng.uniform());
            [x, y, STEPS[region(x)] + 5e-6 * rng.normal()]
        })
        .collect();
    let points: Vec<[f64; 3]> = flat.iter().map(|q| turned(*q)).collect();
    let mut p = Project::default();
    p.elements.insert(id(1), oriented(&points, &vec![turned([0., 0., 1.]); points.len()]));
    let body = step_plate_body_at(turned);
    let faces = body.faces().len();
    p.elements.insert(id(CAD), Element::Cad { body: Box::new(body), frame: FRAME });
    p.elements.insert(id(ALIGNED), Element::Alignment { from: FRAME, to: FRAME, pose: Rigid::IDENTITY });
    select(&mut p, BOTTOM, id(CAD), (0..faces).map(|f| f < 3).collect());
    let made = cli(&mut p, &material(BOTTOM)).unwrap().0[0];
    let t = thickness(&p, made);
    for (i, q) in flat.iter().enumerate() {
        assert!((t.value(i).unwrap_or_else(|| panic!("{q:?}")) - q[2]).abs() < 1e-9, "{q:?} {:?}", t.value(i));
    }
}

/// The thinnest places of a ball field are walls, not points held by a side; a label tells which it is.
#[test]
fn extremes_leave_out_what_a_side_limits() {
    let mut p = plate();
    let made = cli(&mut p, &format!("compare thickness-wall --source {} --method sphere --max-thickness 10mm", id(1)))
        .unwrap()
        .0;
    let line = format!("compare extreme-search --field {} --count 3 --separation 1mm", made[0]);
    let report = cli(&mut p, &line).unwrap().1;
    for e in list(field(&report, "negative")) {
        assert!((num(field(e, "value")) - 0.002).abs() < 1e-6, "{e:?}");
    }
    assert_eq!(list(field(&report, "negative")).len(), 3);
    let marks = thickness(&p, made[0]).edge_limited().to_vec();
    assert_eq!(num(field(&report, "edge_limited")), marks.iter().filter(|m| **m).count() as f64);
    let at = vertices(&p, id(1))[marks.iter().position(|m| *m).unwrap()].map(|x| x.to_string()).join(",");
    let label = cli(&mut p, &format!("compare point-add-label --source {} --at {at}", made[0])).unwrap().1;
    assert_eq!(field(&label, "edge_limited"), &fid_canon::CValue::Bool(true));
}
