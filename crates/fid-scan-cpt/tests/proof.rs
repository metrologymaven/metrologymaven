//! `CONFORMS` needs a complete proof (SCAN.CMP.CPT AC-20 to AC-25): whatever was measured beside a
//! place and cannot be attributed, or was looked at without what that needs, takes the decision away.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#[path = "../../fid-scan-cmd/tests/synth/mod.rs"]
mod synth;
mod world;
use fid_canon::CValue as V;
use fid_geo_types::Mesh;
use fid_io_reg::Principal;
use fid_scan_cmd::{Element, Project};
use fid_uuid::Uuid;
use synth::*;
use world::*;

/// Points between two points of a scan.
const STEP: f64 = 0.0002;
/// A wall 16 mm wide between z = 0 and z = -`thick`, scanned from both sides: the points, the direction
/// of every side, and the place of the point in the middle of the top. `top` is added to the top.
fn wall(put: fn(V3) -> V3, thick: f64, top: impl Fn(f64, f64) -> f64) -> (Vec<V3>, Vec<V3>, usize) {
    let n = (0.016 / STEP).round() as usize;
    let (mut points, mut normals) = (Vec::new(), Vec::new());
    for side in 0..2 {
        for i in 0..(n + 1) * (n + 1) {
            let (x, y) = ((i % (n + 1)) as f64 * STEP - 0.008, (i / (n + 1)) as f64 * STEP - 0.008);
            let z = if side == 0 { top(x, y) } else { -thick };
            points.push(put([x, y, z]));
            normals.push(put([0., 0., if side == 0 { 1. } else { -1. }]));
        }
    }
    (points, normals, n / 2 * (n + 1) + n / 2)
}
/// The closed nominal of that wall.
fn slab(put: fn(V3) -> V3, thick: f64) -> Element {
    let corners: Vec<V3> = (0..8)
        .map(|i| {
            let s = |bit: usize| if i & bit == 0 { -0.008 } else { 0.008 };
            put([s(1), s(2), if i & 4 == 0 { -thick } else { 0. }])
        })
        .collect();
    let quads: [[u64; 4]; 6] = [[1, 3, 7, 5], [0, 4, 6, 2], [2, 6, 7, 3], [0, 1, 5, 4], [4, 5, 7, 6], [0, 2, 3, 1]];
    let faces: Vec<[u64; 3]> = quads.iter().flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).collect();
    mesh(Mesh::from_points(FRAME, &corners, &faces).unwrap())
}
/// One point in the middle of the top is `out` off.
fn one(out: f64) -> impl Fn(f64, f64) -> f64 {
    move |x, y| if x.abs().max(y.abs()) < 1e-5 { out } else { 0. }
}
/// The nominal 1 and the scan 2 with a place in the middle of the top.
fn world(p: Project, put: fn(V3) -> V3, tolerance: &str) -> (World, String) {
    let mut w = World::new(p);
    let line = format!("{} {tolerance} {RULE}", place(put([0.0001, 0.0001, 0.]), put([0., 0., 1.])));
    let point = w.create(&line).remove(0);
    w.declare(&point, 1e-6);
    (w, point)
}
fn clean(p: &mut Project, cloud: Uuid) -> Uuid {
    let line = format!("cloud remove-outliers --cloud {cloud} --method radius --radius 0.21mm --min-count 3");
    let (made, report) = cli(p, &line).unwrap();
    assert!(num(field(&report, "removed")) >= 1.);
    made[0]
}
fn meshed(p: &mut Project, cloud: Uuid) -> Uuid {
    cli(p, &format!("mesh polygonize-cloud --cloud {cloud} --resolution 0.5mm --max-gap 1mm")).unwrap().0[0]
}
fn normals(p: &mut Project, cloud: Uuid) -> Uuid {
    let made = cli(p, &format!("cloud estimate-normals --cloud {cloud} --k 12")).unwrap().0[0];
    cli(p, &format!("cloud orient-normals --cloud {made} --propagate --axis z")).unwrap().0[0]
}
/// Evaluates `point` on each of `actual`; none may conform. The rows.
fn never_good(w: &mut World, point: &str, actual: &[Uuid]) -> Vec<V> {
    let mut rows = Vec::new();
    for a in actual {
        let report = w.run(&format!("{EVALUATE} {point} --actual {a}")).unwrap();
        let r = row(&report, point);
        assert_ne!(verdict(&report, point).0, "CONFORMS", "{r:?}");
        rows.push(r.clone());
    }
    rows
}

/// AC-20: a dent of 0.4 mm in a wall of 0.6 mm is nearer to the opposite face. The scan came without
/// normals; those of a later version show the way, and without any the point counts.
#[test]
fn a_dent_past_the_middle_of_a_thin_wall_is_not_the_other_side() {
    for put in [same, turned] {
        let (points, _, dent) = wall(put, 0.0006, one(-0.0004));
        let mut p = Project::default();
        p.elements.insert(id(1), slab(put, 0.0006));
        p.elements.insert(id(2), cloud(&points));
        let with = normals(&mut p, id(2));
        // Normals before and after the dent was taken away.
        let kept = clean(&mut p, with);
        let first = clean(&mut p, id(2));
        let later = normals(&mut p, first);
        let made = [meshed(&mut p, kept), meshed(&mut p, later)];
        let (mut w, point) = world(p, put, TOLERANCE);
        for r in never_good(&mut w, &point, &[with, kept, later, made[0], made[1]]) {
            let outside = field(&r, "points_outside");
            let named = |o: &V| string(field(o, "point")) == format!("{}:{dent}", id(2));
            // The dent joins both faces, so the normals of one can come out turned round, and then all its
            // points are in doubt; only the first ten are named.
            let many = num(field(outside, "count")) > 10.;
            assert!(many || list(field(outside, "worst")).iter().any(named), "{r:?}");
        }
    }
}

/// The same wall without a dent is good when the scan has its normals. Where the program guessed them the
/// other face is too near; behind a wall thicker than the search radius a guess is enough.
#[test]
fn a_good_thin_wall_is_still_good() {
    for put in [same, turned] {
        let (points, n, _) = wall(put, 0.0006, |_, _| 0.);
        let mut p = Project::default();
        p.elements.insert(id(1), slab(put, 0.0006));
        p.elements.insert(id(2), oriented(&points, &n));
        p.elements.insert(id(3), cloud(&points));
        let later = normals(&mut p, id(3));
        let made = [meshed(&mut p, id(2)), meshed(&mut p, later)];
        let (mut w, point) = world(p, put, TOLERANCE);
        let good = ("CONFORMS".into(), None);
        for (actual, want) in [(id(2), good.clone()), (made[0], good)]
            .into_iter()
            .chain([later, made[1]].map(|a| (a, said("NOT_DECIDABLE", "side_not_measured"))))
        {
            let report = w.run(&format!("{EVALUATE} {point} --actual {actual}")).unwrap();
            assert_eq!(verdict(&report, &point), want, "{:?}", row(&report, &point));
            if want.1.is_some() {
                assert!(string(field(row(&report, &point), "help")).contains("position of the scanner"));
            }
        }
        let (points, _, _) = wall(put, 0.003, |_, _| 0.);
        let mut p = Project::default();
        p.elements.insert(id(1), slab(put, 0.003));
        p.elements.insert(id(3), cloud(&points));
        let later = normals(&mut p, id(3));
        let made = meshed(&mut p, later);
        let (mut w, point) = world(p, put, TOLERANCE);
        for actual in [later, made] {
            let report = w.run(&format!("{EVALUATE} {point} --actual {actual}")).unwrap();
            assert_eq!(verdict(&report, &point), ("CONFORMS".into(), None), "{:?}", row(&report, &point));
        }
    }
}

/// AC-21: a peak or dent higher than the search radius, removed and meshed over.
#[test]
fn what_lies_beyond_the_search_radius_counts() {
    for put in [same, turned] {
        for out in [0.0004, -0.0004, 0.004, -0.0009] {
            let (points, n, _) = wall(put, 0.001, one(out));
            let mut p = Project::default();
            p.elements.insert(id(1), slab(put, 0.001));
            p.elements.insert(id(2), oriented(&points, &n));
            let kept = clean(&mut p, id(2));
            let made = meshed(&mut p, kept);
            let tight = "--upper 0.10mm --lower -0.10mm --search-radius 0.15mm";
            let (mut w, point) = world(p, put, tight);
            for r in never_good(&mut w, &point, &[id(2), kept, made]) {
                assert!(num(field(field(&r, "points_outside"), "count")) >= 1., "{out}: {r:?}");
            }
        }
    }
}

/// AC-22: one spot of a 1 mm plate was measured at 0.6 mm; the outliers were removed and the rest meshed.
#[test]
fn a_thickness_after_points_were_removed_decides_nothing() {
    let (points, n, _) = wall(same, 0.001, one(-0.0004));
    let mut p = Project::default();
    p.elements.insert(id(2), oriented(&points, &n));
    let kept = clean(&mut p, id(2));
    let made = meshed(&mut p, kept);
    // A mesh that only lost a corner far away as well.
    let cut = cli(&mut p, &format!("mesh cut-plane --mesh {made} --point 0.007,0,0 --normal 1,0,0 --side negative"));
    let cut = cut.unwrap().0[0];
    let fields: Vec<Uuid> = [made, cut]
        .iter()
        .map(|m| cli(&mut p, &format!("compare thickness-wall --source {m} --max-thickness 5mm")).unwrap().0[0])
        .collect();
    let mut w = World::new(p);
    for made in fields {
        let line = format!("compare thickness-create-points --plan plan-1 --field {made} {RULE}");
        let point =
            w.create(&format!("{line} --lower 0.0009 --upper 0.0011 --at 0.0001,0.0001,0 --snap 2mm")).remove(0);
        w.declare(&point, 1e-6);
        let report = w.run(&format!("{EVALUATE} {point}")).unwrap();
        assert!((num(field(row(&report, &point), "value")) - 0.001).abs() < 1e-5);
        assert_eq!(verdict(&report, &point), said("NOT_DECIDABLE", "points_not_checked"));
        assert_eq!(w.record(&report, &point).decision().reason(), Some("points_not_checked"));
        assert!(string(field(row(&report, &point), "help")).contains("a mesh that was imported"));
        // A drawing can say why.
        let mut p = w.state.project.clone();
        let label = cli(&mut p, &format!("compare point-add-label --source {point}")).unwrap().0[0];
        let shown = p.label(label).unwrap().judged.unwrap();
        assert_eq!(shown.decision, "NOT_DECIDABLE");
        assert_eq!(shown.reason.as_deref(), Some(string(field(row(&report, &point), "reason"))));
        assert!(shown.help.unwrap().contains("a mesh that was imported"));
    }
}

/// AC-22: an overhang of 0.5 mm is cut off, and the edge is where it should be.
#[test]
fn an_edge_after_a_cut_decides_nothing() {
    let mut p = Project::default();
    p.elements.insert(id(1), Element::Cad { body: Box::new(plate_body()), frame: FRAME });
    let part = edge_fixture("edge_plate_trimmed");
    // The trimmed edge is 0.5 mm short; the same part drawn 1 mm longer is 0.5 mm long.
    let points: Vec<V3> = (0..part.vertex_count())
        .map(|i| part.vertex(i).unwrap())
        .map(|q| if q[0] > 0.0994 { [q[0] + 0.001, q[1], q[2]] } else { q })
        .collect();
    let triangles: Vec<[u64; 3]> = part.triangles().collect();
    p.elements.insert(id(2), mesh(Mesh::from_points(FRAME, &points, &triangles).unwrap()));
    let line = format!("mesh cut-plane --mesh {} --point 0.1,0,0 --normal 1,0,0 --side negative", id(2));
    let cut = cli(&mut p, &line).unwrap().0[0];
    let line = "compare edge-trim --face top --edges e2 --spacing 10mm --search 3mm --method mesh_free_boundary";
    let made = cli(&mut p, &format!("{line} --nominal {} --actual {cut}", id(1))).unwrap().0[0];
    let mut w = World::new(p);
    let line = format!("compare edge-create-points --plan plan-1 --edge-comparison {made} {RULE}");
    let point = w.create(&format!("{line} --stations 3 --component trim --upper 0.0001 --lower -0.0001")).remove(0);
    w.declare(&point, 1e-6);
    let report = w.run(&format!("{EVALUATE} {point}")).unwrap();
    assert!(num(field(row(&report, &point), "value")).abs() < 0.0001);
    assert_eq!(verdict(&report, &point), said("NOT_DECIDABLE", "points_not_checked"));
}

/// AC-23: a wedge of 20 degrees. The displacement does not bound the thickness, so nothing is decided.
#[test]
fn a_smoothed_wedge_decides_no_thickness() {
    let slope = 20f64.to_radians().tan();
    let mut rng = Rng(23);
    let n = 60usize;
    let (mut points, mut triangles) = (Vec::new(), Vec::new());
    for side in 0..2u64 {
        let first = points.len() as u64;
        for i in 0..(n + 1) * (n + 1) {
            let (x, y) = ((i % (n + 1)) as f64 * 0.0003, (i / (n + 1)) as f64 * 0.0003);
            let z = if side == 0 { 0.002 + slope * x } else { 0. };
            points.push([x, y, z + 2e-5 * rng.normal()]);
        }
        for k in 0..n * n {
            let a = first + (k / n * (n + 1) + k % n) as u64;
            let (b, c, d) = (a + 1, a + n as u64 + 2, a + n as u64 + 1);
            triangles.extend(if side == 0 { [[a, b, c], [a, c, d]] } else { [[a, c, b], [a, d, c]] });
        }
    }
    let mut p = Project::default();
    p.elements.insert(id(1), mesh(Mesh::from_points(FRAME, &points, &triangles).unwrap()));
    let line = format!("mesh smooth --mesh {} --max-displacement 0.03mm --iterations 5", id(1));
    let smooth = cli(&mut p, &line).unwrap().0[0];
    let made = cli(&mut p, &format!("compare thickness-wall --source {smooth} --max-thickness 20mm")).unwrap().0[0];
    let mut w = World::new(p);
    let line = format!("compare thickness-create-points --plan plan-1 --field {made} {RULE} --snap 0.2mm");
    let mut read = 0;
    for k in 0..12 {
        let (x, y) = (0.004 + 0.0007 * f64::from(k), 0.009);
        let point =
            w.create(&format!("{line} --lower 0.0001 --upper 0.02 --at {x},{y},{}", 0.002 + slope * x)).remove(0);
        w.declare(&point, 1e-6);
        let report = w.run(&format!("{EVALUATE} {point}")).unwrap();
        // Noise can take the value of a vertex away.
        if *field(row(&report, &point), "value") == V::Null {
            assert_eq!(verdict(&report, &point), said("NOT_DECIDABLE", "no_match"));
            continue;
        }
        read += 1;
        assert_eq!(verdict(&report, &point), said("NOT_DECIDABLE", "shape_changed"));
        assert!(string(field(row(&report, &point), "help")).contains("a mesh that was imported"));
    }
    assert!(read > 3, "{read}");
}

/// AC-24: what was left out is said, and leaving out everything proves nothing.
#[test]
fn leaving_points_out_is_said_and_leaves_enough() {
    let (points, n, high) = wall(same, 0.001, one(0.0003));
    let all = points.len();
    let mut p = Project::default();
    p.elements.insert(id(1), slab(same, 0.001));
    p.elements.insert(id(2), oriented(&points, &n));
    let (mut w, point) = world(p, same, TOLERANCE);
    let line = format!("{EVALUATE} {point} --actual {}", id(2));
    let report = w.run(&format!("{line} --excluded {}:0-{} --exclusion-reason x", id(2), all - 1)).unwrap();
    assert_eq!(verdict(&report, &point), said("NOT_DECIDABLE", "too_few_points_left"));

    let one = format!("{line} --excluded {}:{high} --exclusion-reason dust", id(2));
    let report = w.run(&one).unwrap();
    assert_eq!(verdict(&report, &point), ("CONFORMS".into(), None));
    let left = field(row(&report, &point), "points_left_out");
    let (count, of) = (num(field(left, "count")), num(field(left, "of")));
    assert!(count == 1. && of > 200., "{left:?}");
    assert_eq!(string(field(left, "note")), format!("after 1 of {of} points were left out by a person"));
    // The record itself says it.
    let text = String::from_utf8(w.record(&report, &point).canonical_json().to_vec()).unwrap();
    assert!(text.contains("points_left_out") && text.contains("left out by a person"), "{text}");
    // And the label that shows the value.
    let (made, label) = cli(&mut w.state.project, &format!("compare point-add-label --source {point}")).unwrap();
    assert!(w.state.project.label(made[0]).unwrap().note.unwrap().contains("left out by a person"));
    assert_eq!(string(field(&label, "points_left_out")), format!("after 1 of {of} points were left out by a person"));
}

/// AC-24: no person has accepted what an agent left out.
#[test]
fn an_exclusion_by_an_agent_does_not_make_a_part_good() {
    let (points, n, high) = wall(same, 0.001, one(0.0003));
    let mut p = Project::default();
    p.elements.insert(id(1), slab(same, 0.001));
    p.elements.insert(id(2), oriented(&points, &n));
    let mut w = World::new(p);
    let line = format!("{} {TOLERANCE} {RULE}", place([0.0001, 0.0001, 0.], [0., 0., 1.]));
    let out = w.run_as(Principal::Agent, &line).unwrap();
    let point = string(&list(field(&out, "outputs"))[0]).to_owned();
    w.declare(&point, 1e-6);
    let line = format!("{EVALUATE} {point} --actual {} --excluded {}:{high} --exclusion-reason dust", id(2), id(2));
    let report = w.run_as(Principal::Agent, &line).unwrap();
    assert_eq!(verdict(&report, &point), said("NOT_DECIDABLE", "exclusion_not_accepted"));
    let note = string(field(field(row(&report, &point), "points_left_out"), "note"));
    assert!(note.ends_with("by an agent"), "{note}");
}

/// AC-19: the table under a plate lies behind its opposite face. Under a nominal that is one open sheet
/// nothing tells it from a dent, and a single point there is no table.
#[test]
fn a_table_behind_the_part_is_named_and_a_lone_point_is_not_a_table() {
    for put in [same, turned] {
        let (points, n, _) = wall(put, 0.001, |_, _| 0.);
        let table: Vec<V3> =
            (0..441).map(|i| put([(i % 21) as f64 * 1e-3 - 0.01, (i / 21) as f64 * 1e-3 - 0.01, -0.02])).collect();
        let up = put([0., 0., 1.]);
        let with = |more: &[V3]| {
            let (mut p, mut m) = (points.clone(), n.clone());
            p.extend(more);
            m.extend(more.iter().map(|_| up));
            oriented(&p, &m)
        };
        let mut p = Project::default();
        p.elements.insert(id(1), slab(put, 0.001));
        p.elements.insert(id(2), with(&table));
        p.elements.insert(id(3), with(&[put([0., 0., -0.02])]));
        p.elements.insert(id(4), mesh(flat(put, |_, _| 0.)));
        p.origins.insert(id(2), "imported from part.e57, earlier processing unknown".into());
        let (mut w, point) = world(p, put, TOLERANCE);
        let report = w.run(&format!("{EVALUATE} {point} --actual {}", id(2))).unwrap();
        assert_eq!(verdict(&report, &point), ("CONFORMS".into(), None), "{:?}", row(&report, &point));
        let behind = field(field(row(&report, &point), "points_outside"), "not_judged");
        // Within 2 mm beside the line through the place.
        assert_eq!(num(field(behind, "count")), 11.);
        assert!((num(field(behind, "largest_distance")) - 0.019).abs() < 1e-9);
        assert!(string(field(behind, "note")).contains("table"));
        let origin = &list(field(&report, "origins"))[0];
        assert_eq!(
            string(field(origin, "origin")),
            "imported from part.e57, earlier processing unknown, nothing changed since"
        );
        never_good(&mut w, &point, &[id(3)]);
        let line = format!("{} {TOLERANCE} {RULE}", place_on(id(4), put([0.0001, 0.0001, 0.]), up));
        let open = w.create(&line).remove(0);
        w.declare(&open, 1e-6);
        let rows = never_good(&mut w, &open, &[id(2)]);
        assert_eq!(string(field(&rows[0], "reason")), "points_outside_tolerance");
        let help = string(field(&rows[0], "help"));
        assert!(help.contains("excluded by name") && help.contains("nominal with two sides"), "{help}");
    }
}

/// An evaluation can be stopped at any time and then leaves nothing.
#[test]
fn an_evaluation_can_be_stopped() {
    use std::sync::{atomic::AtomicUsize, atomic::Ordering::Relaxed, Arc};
    let (points, n, _) = wall(same, 0.001, |_, _| 0.);
    let mut p = Project::default();
    p.elements.insert(id(1), slab(same, 0.001));
    p.elements.insert(id(2), oriented(&points, &n));
    let (mut w, point) = world(p, same, TOLERANCE);
    let line = format!("{EVALUATE} {point} --actual {}", id(2));
    let asked = Arc::new(AtomicUsize::new(0));
    let stop_after = |w: &mut World, limit: usize| {
        asked.store(0, Relaxed);
        let count = asked.clone();
        w.state.project.cancel = fid_scan_cmd::Cancel::when(move || count.fetch_add(1, Relaxed) >= limit);
        w.run(&line)
    };
    let events = w.state.journal.len();
    stop_after(&mut w, usize::MAX).unwrap();
    let all = asked.load(Relaxed);
    assert!(all > 5, "{all}");
    w.state.journal.truncate(events);
    w.state.results = w.first.results.clone();
    for limit in [0, 1, all / 2, all - 1] {
        let e = stop_after(&mut w, limit).unwrap_err();
        assert!(e.code().ends_with("cancelled"), "{e}");
        assert_eq!((w.state.journal.len(), w.state.results.len()), (events, 0));
    }
}

/// AC-26: a hole at the place that a mesh spans, or a gap beside it, is no measurement.
#[test]
fn a_mesh_over_a_hole_measured_nothing() {
    for put in [same, turned] {
        for wide in [0.0006, 0.001, 0.0014] {
            let (points, n, _) = wall(put, 0.003, |_, _| 0.);
            // The points of the top lie as those of a wall without a turn.
            let (flat, _, _) = wall(same, 0.003, |_, _| 0.);
            let kept: Vec<usize> =
                (0..points.len()).filter(|&i| flat[i][2] < 0. || flat[i][0].hypot(flat[i][1]) > 0.5 * wide).collect();
            let of = |v: &[V3]| kept.iter().map(|&i| v[i]).collect::<Vec<_>>();
            let mut p = Project::default();
            p.elements.insert(id(1), slab(put, 0.003));
            p.elements.insert(id(2), oriented(&of(&points), &of(&n)));
            let line = format!("mesh polygonize-cloud --cloud {} --resolution 1mm --max-gap 2mm", id(2));
            let made = cli(&mut p, &line).unwrap().0[0];
            let mut w = World::new(p);
            let up = put([0., 0., 1.]);
            for (x, radius) in [(0.0001, 0.3), (0.0001, 2.), (0.0012, 2.)] {
                let tolerance = format!("--upper 0.1mm --lower -0.1mm --search-radius {radius}mm");
                let point = w.create(&format!("{} {tolerance} {RULE}", place(put([x, 0.0001, 0.]), up))).remove(0);
                w.declare(&point, 1e-6);
                for actual in [id(2), made] {
                    let line = format!("{EVALUATE} {point} --actual {actual} --run {actual}");
                    let report = w.run(&line).unwrap();
                    let r = row(&report, &point);
                    assert_eq!(verdict(&report, &point), said("NOT_DECIDABLE", "no_match"), "{wide} {radius}: {r:?}");
                    assert_eq!((field(r, "value"), field(r, "record")), (&V::Null, &V::Null));
                    // A cloud with nothing near the place has no value at all.
                    assert!(string(field(r, "help")).contains("Scan the place again"), "{r:?}");
                }
            }
        }
    }
}

/// AC-27: how much the tolerance allows on one side says nothing about which face a point is of.
#[test]
fn a_wide_tolerance_on_one_side_hides_no_dent() {
    for put in [same, turned] {
        let (points, n, _) = wall(put, 0.001, one(-0.0006));
        let mut p = Project::default();
        p.elements.insert(id(1), slab(put, 0.001));
        p.elements.insert(id(2), oriented(&points, &n));
        p.elements.insert(id(3), cloud(&points));
        let guessed = normals(&mut p, id(3));
        let kept = [id(2), guessed].map(|c| clean(&mut p, c));
        let made = kept.map(|c| meshed(&mut p, c));
        for tolerance in ["--upper 1mm --lower -0.05mm", "--upper 0.05mm --lower -1mm"] {
            let (mut w, point) = world(p.clone(), put, &format!("{tolerance} --search-radius 2mm"));
            let all = [id(2), guessed, kept[0], kept[1], made[0], made[1]];
            // The second tolerance allows the dent.
            if tolerance.contains("lower -1mm") {
                let report = w.run(&format!("{EVALUATE} {point} --actual {}", id(2))).unwrap();
                assert_eq!(verdict(&report, &point), ("CONFORMS".into(), None), "{:?}", row(&report, &point));
            } else {
                never_good(&mut w, &point, &all);
            }
        }
    }
}

/// AC-28: dents that end at the opposite face or just before it, of one point and of a patch, with
/// normals that the program guessed.
#[test]
fn a_dent_down_to_the_other_face_is_not_that_face() {
    for (k, short) in [0., 0.00002, 0.00005, 0.0001, 0.00012].into_iter().enumerate() {
        for patch in [0., 0.0002, 0.0004, 0.0006] {
            for thick in [0.0006, 0.001] {
                let deep = short - thick;
                let top = move |x: f64, y: f64| if x.abs().max(y.abs()) < patch + 1e-5 { deep } else { 0. };
                let put = [same, turned][k % 2];
                let (points, _, _) = wall(put, thick, top);
                let mut p = Project::default();
                p.elements.insert(id(1), slab(put, thick));
                p.elements.insert(id(2), cloud(&points));
                let guessed = normals(&mut p, id(2));
                let made = meshed(&mut p, guessed);
                let (mut w, point) = world(p, put, TOLERANCE);
                never_good(&mut w, &point, &[guessed, made]);
            }
        }
    }
}

/// AC-29: neighbours that are wrong together do not vouch for each other. The normals of a dent of many
/// points are turned round, and it ends far from the opposite face, near to it or on it.
#[test]
fn a_dent_with_turned_normals_is_not_another_face() {
    for put in [same, turned] {
        for deep in [-0.0008, -0.002, -0.0025, -0.00295, -0.003, -0.0032, -0.005] {
            for patch in [0.00022, 0.00042, 0.00062] {
                let dent = move |x: f64, y: f64| (x - 0.0008).abs().max(y.abs()) < patch;
                let (points, mut n, _) = wall(put, 0.003, move |x, y| if dent(x, y) { deep } else { 0. });
                let (flat, _, _) = wall(same, 0.003, |_, _| 0.);
                let mut own = 0;
                for (q, n) in flat.iter().zip(&mut n).filter(|(q, _)| q[2] == 0. && dent(q[0], q[1])) {
                    assert!(q[2] == 0.);
                    *n = n.map(|v| -v);
                    own += 1;
                }
                assert!(own >= 4);
                let mut p = Project::default();
                p.elements.insert(id(1), slab(put, 0.003));
                p.elements.insert(id(2), oriented(&points, &n));
                let (mut w, point) = world(p, put, TOLERANCE);
                never_good(&mut w, &point, &[id(2)]);
            }
        }
    }
}

/// AC-30: a good face stays good although the other one is off, and is not when that one was not scanned
/// well enough to say where it is.
#[test]
fn the_other_face_may_be_off() {
    for put in [same, turned] {
        for off in [0.0002, -0.0003] {
            let (points, n, _) = wall(put, 0.003 + off, |_, _| 0.);
            let mut p = Project::default();
            p.elements.insert(id(1), slab(put, 0.003));
            p.elements.insert(id(2), oriented(&points, &n));
            let half = points.len() / 2;
            let few: Vec<usize> = (0..points.len()).filter(|i| *i < half || i % 50 == 0).collect();
            let of = |v: &[V3]| few.iter().map(|&i| v[i]).collect::<Vec<_>>();
            p.elements.insert(id(3), oriented(&of(&points), &of(&n)));
            let (mut w, point) = world(p, put, TOLERANCE);
            let report = w.run(&format!("{EVALUATE} {point} --actual {}", id(2))).unwrap();
            assert_eq!(verdict(&report, &point), ("CONFORMS".into(), None), "{:?}", row(&report, &point));
            // Beyond the nominal of the other face the few points lie as those of a table do.
            if off < 0. {
                never_good(&mut w, &point, &[id(3)]);
            }
        }
    }
}

/// AC-31: a point that is missing here and one too many on the other face is named.
#[test]
fn a_point_that_changed_its_face_is_named() {
    for put in [same, turned] {
        let (points, _, dent) = wall(put, 0.003, one(-0.003));
        let mut p = Project::default();
        p.elements.insert(id(1), slab(put, 0.003));
        p.elements.insert(id(2), cloud(&points));
        let guessed = normals(&mut p, id(2));
        let (mut w, point) = world(p, put, TOLERANCE);
        let report = w.run(&format!("{EVALUATE} {point} --actual {guessed}")).unwrap();
        let swapped = field(field(row(&report, &point), "points_outside"), "swapped");
        assert!(num(field(swapped, "count")) >= 1., "{:?}", row(&report, &point));
        let named = format!("{}:{dent}", id(2));
        let points = list(field(swapped, "points"));
        assert!(points.iter().any(|p| string(p) == named), "{swapped:?}");
        assert_eq!(verdict(&report, &point), said("NOT_DECIDABLE", "points_swapped"));
        assert!(string(field(row(&report, &point), "help")).contains("exclude it by name"));
        // A person who looked at it can leave it out, and that is said.
        let names: Vec<&str> = points.iter().map(string).collect();
        let line = format!("{EVALUATE} {point} --actual {guessed} --excluded {}", names.join(","));
        let report = w.run(&format!("{line} --exclusion-reason outlier")).unwrap();
        assert_eq!(verdict(&report, &point), ("CONFORMS".into(), None), "{:?}", row(&report, &point));
        assert!(!matches!(field(row(&report, &point), "points_left_out"), V::Null));
    }
}

/// AC-26: a larger search radius does not make a hole at the place smaller.
#[test]
fn a_large_radius_hides_no_hole() {
    let (points, n, _) = wall(same, 0.003, |_, _| 0.);
    for (wide, radii) in [(0.0012, [1., 3., 5.]), (0.0016, [2., 5., 7.5])] {
        let kept: Vec<usize> = (0..points.len())
            .filter(|&i| points[i][2] < 0. || (points[i][0] - 1e-4).hypot(points[i][1] - 1e-4) > 0.5 * wide)
            .collect();
        let of = |v: &[V3]| kept.iter().map(|&i| v[i]).collect::<Vec<_>>();
        let mut p = Project::default();
        p.elements.insert(id(1), slab(same, 0.003));
        p.elements.insert(id(2), oriented(&of(&points), &of(&n)));
        let line = format!("mesh polygonize-cloud --cloud {} --resolution 1mm --max-gap 2mm", id(2));
        let made = cli(&mut p, &line).unwrap().0[0];
        for radius in radii {
            let tolerance = format!("--upper 0.1mm --lower -0.1mm --search-radius {radius}mm");
            let (mut w, point) = world(p.clone(), same, &tolerance);
            for r in never_good(&mut w, &point, &[id(2), made]) {
                assert_eq!(string(field(&r, "reason")), "no_match", "{wide} {radius}: {r:?}");
            }
        }
    }
}

/// AC-35: a layer of pores is not the other face, which was not scanned at all.
#[test]
fn a_layer_of_pores_is_not_the_other_face() {
    for every in [2, 3] {
        for deep in [0.0017, 0.002, 0.0023, 0.0026] {
            for turned_round in [false, true] {
                let (points, n, _) = wall(same, 0.003, |_, _| 0.);
                let (mut kept, mut normals) = (Vec::new(), Vec::new());
                for (k, (q, m)) in points.iter().zip(&n).enumerate().filter(|(_, (q, _))| q[2] == 0.) {
                    let low = k % every == 1;
                    kept.push([q[0], q[1], if low { -deep } else { 0. }]);
                    normals.push(if low && turned_round { m.map(|x| -x) } else { *m });
                }
                let mut p = Project::default();
                p.elements.insert(id(1), slab(same, 0.003));
                p.elements.insert(id(2), oriented(&kept, &normals));
                let (mut w, point) = world(p, same, TOLERANCE);
                never_good(&mut w, &point, &[id(2)]);
            }
        }
    }
}

/// AC-36: the normals of a file can be turned round, too: dents of 1 to 25 points that end on the opposite face.
#[test]
fn turned_normals_of_a_file_hide_no_dent() {
    for thick in [0.002, 0.0025, 0.003] {
        for half in [0i32, 1, 2] {
            for (short, radius) in [0., 0.00001, 0.00005].into_iter().flat_map(|s| [(s, 1.), (s, 1.5), (s, 2.)]) {
                let r = f64::from(half) * STEP + 1e-5;
                let dent = move |x: f64, y: f64| x.abs().max(y.abs()) < r;
                let (points, mut n, _) = wall(same, thick, move |x, y| if dent(x, y) { short - thick } else { 0. });
                let top = points.len() / 2;
                for k in (0..top).filter(|k| dent(points[*k][0], points[*k][1])) {
                    n[k] = n[k].map(|x| -x);
                }
                let mut p = Project::default();
                p.elements.insert(id(1), slab(same, thick));
                p.elements.insert(id(2), oriented(&points, &n));
                let tolerance = format!("--upper 0.1mm --lower -0.1mm --search-radius {radius}mm");
                let (mut w, point) = world(p, same, &tolerance);
                never_good(&mut w, &point, &[id(2)]);
            }
        }
    }
}

/// AC-37: what an exclusion takes away besides what it was meant for is said.
#[test]
fn an_exclusion_says_what_it_hides() {
    let (mut points, n, high) = wall(same, 0.003, one(0.0003));
    points[high + 3][2] = -0.0004;
    let mut p = Project::default();
    p.elements.insert(id(1), slab(same, 0.003));
    p.elements.insert(id(2), oriented(&points, &n));
    let (mut w, point) = world(p, same, TOLERANCE);
    let line = format!("{EVALUATE} {point} --actual {} --exclusion-reason dust --excluded", id(2));
    let report = w.run(&format!("{line} {}:{high}-{}", id(2), high + 4)).unwrap();
    let hidden = field(field(row(&report, &point), "points_outside"), "excluded_outside");
    assert_eq!(num(field(hidden, "count")), 2.);
    assert!((num(field(hidden, "worst")) + 0.0004).abs() < 1e-12);
    let report = w.run(&format!("{line} {}:{high}", id(2))).unwrap();
    assert_ne!(verdict(&report, &point).0, "CONFORMS");
}

/// AC-39: the help for a cloud without normals can be copied, and what it says works.
#[test]
fn the_help_for_a_cloud_without_normals_works() {
    let (points, _, _) = wall(same, 0.001, |_, _| 0.);
    let half = points.len() / 2;
    let mut p = Project::default();
    p.elements.insert(id(1), slab(same, 0.001));
    p.elements.insert(id(2), cloud(&points[..half]));
    p.elements.insert(id(3), cloud(&points[half..]));
    let merged = cli(&mut p, &format!("cloud merge-clouds --clouds {} {}", id(2), id(3))).unwrap().0[0];
    let guessed = normals(&mut p, merged);
    let (mut w, point) = world(p, same, TOLERANCE);
    let report = w.run(&format!("{EVALUATE} {point} --actual {guessed}")).unwrap();
    assert_eq!(verdict(&report, &point), said("NOT_DECIDABLE", "side_not_measured"));
    let help = string(field(row(&report, &point), "help")).to_owned();
    let commands = help.split("merged: ").nth(1).unwrap().split(". NEW").next().unwrap();
    let commands: Vec<&str> = commands.split(" ; ").map(|c| c.strip_prefix("fid ").unwrap()).collect();
    assert_eq!(commands.len(), 4, "{help}");
    let mut made = Vec::new();
    for (pair, height) in commands.chunks(2).zip(["0.3", "-0.3"]) {
        let first = cli(&mut w.state.project, pair[0]).unwrap().0[0];
        let second = pair[1].replace("NEW", &first.to_string()).replace("X,Y,Z", &format!("0,0,{height}"));
        made.push(cli(&mut w.state.project, &second).unwrap().0[0]);
    }
    let line = format!("cloud merge-clouds --clouds {} {}", made[0], made[1]);
    let both = cli(&mut w.state.project, &line).unwrap().0[0];
    let report = w.run(&format!("{EVALUATE} {point} --actual {both}")).unwrap();
    assert_eq!(verdict(&report, &point), ("CONFORMS".into(), None), "{:?}", row(&report, &point));
}

/// AC-40: a good place says how finely it was looked at, and a hole below that is really not seen.
#[test]
fn a_good_place_says_how_small_a_hole_it_could_miss() {
    let (points, n, middle) = wall(same, 0.003, |_, _| 0.);
    for pinhole in [false, true] {
        let kept: Vec<usize> = (0..points.len()).filter(|&i| !pinhole || i != middle + 1).collect();
        let of = |v: &[V3]| kept.iter().map(|&i| v[i]).collect::<Vec<_>>();
        let mut p = Project::default();
        p.elements.insert(id(1), slab(same, 0.003));
        p.elements.insert(id(2), oriented(&of(&points), &of(&n)));
        let (mut w, point) = world(p, same, TOLERANCE);
        let report = w.run(&format!("{EVALUATE} {point} --actual {}", id(2))).unwrap();
        let r = row(&report, &point);
        assert_eq!(verdict(&report, &point), ("CONFORMS".into(), None), "{r:?}");
        let outside = field(r, "points_outside");
        let [seen, allowed] = ["no_gap_of", "widest_gap_allowed"].map(|k| num(field(outside, k)));
        // Between points 0.2 mm apart there is a circle of 0.283 mm, and where one is missing one of 0.4 mm.
        let real = if pinhole { 0.0004 } else { 0.0002 * 2f64.sqrt() };
        assert!(seen >= real && seen < 1.35 * real && seen <= allowed, "{seen} {real}");
        let said = string(field(r, "coverage"));
        let shown = format!("no gap wider than {:.2} mm", (seen * 1e5).ceil() / 100.);
        assert!(said.starts_with(&shown) && said.contains("within 2.00 mm") && said.contains("smaller hole"), "{said}");
        let label = cli(&mut w.state.project, &format!("compare point-add-label --source {point}")).unwrap().0[0];
        assert_eq!(w.state.project.label(label).unwrap().judged.unwrap().coverage.as_deref(), Some(said));
    }
}
