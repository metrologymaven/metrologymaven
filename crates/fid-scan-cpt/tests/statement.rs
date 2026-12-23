//! What a place on a scan is told to be (SCAN.CMP.CPT REQ-014, REQ-020, REQ-023, D-130): a defect shows in the
//! counts, in what nobody can attribute, or in the size of a defect that could have been missed, and never does
//! the program say that a place is good.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#[path = "../../fid-geo-cad/tests/common/solids.rs"]
mod solids;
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
    let line = format!("{} {tolerance}", place(put([0.0001, 0.0001, 0.]), put([0., 0., 1.])));
    let point = w.create(&line).remove(0);
    w.declare(&point, 1e-6);
    (w, point)
}
fn filtered(p: &mut Project, cloud: Uuid) -> Uuid {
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
/// Whether a defect `wide` millimetres wide shows in what is said of a place.
fn shows(row: &V, wide: f64) -> bool {
    let codes = against(row);
    could_miss(row) >= wide
        || ["points_outside_limits", "points_unclear"].iter().any(|c| codes.contains(&(*c).to_owned()))
}
/// Evaluates `point` on each of `actual`; a defect `wide` millimetres wide has to show. The rows.
fn all_show(w: &mut World, point: &str, actual: &[Uuid], wide: f64) -> Vec<V> {
    let mut rows = Vec::new();
    for a in actual {
        let report = w.run(&format!("{EVALUATE} {point} --actual {a}")).unwrap();
        let r = row(&report, point);
        assert!(shows(r, wide), "{wide}: {r:?}");
        rows.push(r.clone());
    }
    rows
}
fn count(row: &V, of: &str, k: &str) -> f64 {
    num(field(field(field(row, "statement"), of), k))
}
/// The points around a place that have no answer; the member is there only where there are some.
fn no_answer(row: &V) -> f64 {
    let V::Obj(other) = field(field(row, "statement"), "not_judged") else { panic!("{row:?}") };
    other.get("no_answer").map_or(0., num)
}
fn words(row: &V) -> &str {
    string(field(field(row, "statement"), "text"))
}
/// A point missing in the grid leaves a circle of twice its step, without what the noise takes.
const ONE_MISSING: f64 = 0.39;

/// AC-20: a dent of 0.4 mm in a wall of 0.6 mm is nearer to the opposite face. The scan came without
/// normals; those of a later version show the way, and without any the point counts.
#[test]
fn a_dent_past_the_middle_of_a_thin_wall_is_not_the_other_side() {
    for put in [same, turned] {
        let (points, _, _) = wall(put, 0.0006, one(-0.0004));
        let mut p = Project::default();
        p.elements.insert(id(1), slab(put, 0.0006));
        p.elements.insert(id(2), cloud(&points));
        let with = normals(&mut p, id(2));
        // Normals before and after the dent was taken away.
        let kept = filtered(&mut p, with);
        let first = filtered(&mut p, id(2));
        let later = normals(&mut p, first);
        let made = [meshed(&mut p, kept), meshed(&mut p, later)];
        let (mut w, point) = world(p, put, TOLERANCE);
        for r in all_show(&mut w, &point, &[with, kept, later, made[0], made[1]], ONE_MISSING) {
            assert!(could_miss(&r) >= ONE_MISSING, "{r:?}");
        }
    }
}

/// Nothing is said against the same wall without a dent, whether its normals were measured or guessed, and no more
/// could be missed than what lies between its points.
#[test]
fn nothing_is_said_against_a_good_wall() {
    for put in [same, turned] {
        for thick in [0.0006, 0.003] {
            let (points, n, _) = wall(put, thick, |_, _| 0.);
            let mut p = Project::default();
            p.elements.insert(id(1), slab(put, thick));
            p.elements.insert(id(2), oriented(&points, &n));
            p.elements.insert(id(3), cloud(&points));
            let later = normals(&mut p, id(3));
            let made = [meshed(&mut p, id(2)), meshed(&mut p, later)];
            let (mut w, point) = world(p, put, TOLERANCE);
            for actual in [id(2), later, made[0], made[1]] {
                let report = w.run(&format!("{EVALUATE} {point} --actual {actual}")).unwrap();
                let r = row(&report, &point);
                assert_eq!(verdict(&report, &point), clean(), "{r:?}");
                assert!((0.28..0.4).contains(&could_miss(r)), "{r:?}");
                assert!(words(r).starts_with("All ") && words(r).contains("could be missed"), "{}", words(r));
            }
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
            let kept = filtered(&mut p, id(2));
            let made = meshed(&mut p, kept);
            let tight = "--upper 0.10mm --lower -0.10mm --search-radius 0.15mm";
            let (mut w, point) = world(p, put, tight);
            all_show(&mut w, &point, &[id(2), kept, made], ONE_MISSING);
        }
    }
}

/// AC-22: one spot of a 1 mm plate was measured at 0.6 mm; the outliers were removed and the rest meshed.
#[test]
fn a_thickness_after_points_were_removed_says_so() {
    let (points, n, _) = wall(same, 0.001, one(-0.0004));
    let mut p = Project::default();
    p.elements.insert(id(2), oriented(&points, &n));
    let kept = filtered(&mut p, id(2));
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
        let line = format!("compare thickness-create-points --plan plan-1 --field {made}");
        let point =
            w.create(&format!("{line} --lower 0.0009 --upper 0.0011 --at 0.0001,0.0001,0 --snap 2mm")).remove(0);
        w.declare(&point, 1e-6);
        let report = w.run(&format!("{EVALUATE} {point}")).unwrap();
        assert!((num(field(row(&report, &point), "value")) - 0.001).abs() < 1e-5);
        let codes = against(row(&report, &point));
        assert_eq!(codes[..2], ["surroundings_not_looked_at", "data_removed"], "{codes:?}");
        // A drawing can say why.
        let mut p = w.state.project.clone();
        let label = cli(&mut p, &format!("compare point-add-label --source {point}")).unwrap().0[0];
        let shown = p.label(label).unwrap().judged.unwrap();
        let removed = shown.told.reasons().find(|r| r.0 == "data_removed").unwrap();
        assert!(removed.2.unwrap().contains("a mesh that was imported"));
    }
}

/// AC-22: an overhang of 0.5 mm is cut off, and the edge is where it should be.
#[test]
fn an_edge_after_a_cut_says_so() {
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
    let line = format!("compare edge-create-points --plan plan-1 --edge-comparison {made}");
    let point = w.create(&format!("{line} --stations 3 --component trim --upper 0.0001 --lower -0.0001")).remove(0);
    w.declare(&point, 1e-6);
    let report = w.run(&format!("{EVALUATE} {point}")).unwrap();
    assert!(num(field(row(&report, &point), "value")).abs() < 0.0001);
    assert!(against(row(&report, &point)).contains(&"data_removed".to_owned()));
}

/// AC-23: a wedge of 20 degrees. The displacement does not bound the thickness, so nothing is decided.
#[test]
fn the_thickness_of_a_smoothed_wedge_is_in_doubt() {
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
    let line = format!("compare thickness-create-points --plan plan-1 --field {made} --snap 0.2mm");
    let mut read = 0;
    for k in 0..12 {
        let (x, y) = (0.004 + 0.0007 * f64::from(k), 0.009);
        let point =
            w.create(&format!("{line} --lower 0.0001 --upper 0.02 --at {x},{y},{}", 0.002 + slope * x)).remove(0);
        w.declare(&point, 1e-6);
        let report = w.run(&format!("{EVALUATE} {point}")).unwrap();
        // Noise can take the value of a vertex away.
        if *field(row(&report, &point), "value") == V::Null {
            assert_eq!(verdict(&report, &point), said("NONE", "no_match"));
            continue;
        }
        read += 1;
        assert!(against(row(&report, &point)).contains(&"shape_changed".to_owned()));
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
    let r = row(&report, &point);
    assert!(words(r).starts_with("No point in the file is taken for this face within 2.00 mm"), "{}", words(r));
    assert!(
        words(r).ends_with("cannot be told here, because no measured point of this face is within the limits."),
        "{}",
        words(r)
    );

    let one = format!("{line} --excluded {}:{high} --exclusion-reason dust", id(2));
    let report = w.run(&one).unwrap();
    assert_eq!(verdict(&report, &point), clean());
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
fn an_exclusion_by_an_agent_is_said() {
    let (points, n, high) = wall(same, 0.001, one(0.0003));
    let mut p = Project::default();
    p.elements.insert(id(1), slab(same, 0.001));
    p.elements.insert(id(2), oriented(&points, &n));
    let mut w = World::new(p);
    let line = format!("{} {TOLERANCE}", place([0.0001, 0.0001, 0.], [0., 0., 1.]));
    let out = w.run_as(Principal::Agent, &line).unwrap();
    let point = string(&list(field(&out, "outputs"))[0]).to_owned();
    w.declare(&point, 1e-6);
    let line = format!("{EVALUATE} {point} --actual {} --excluded {}:{high} --exclusion-reason dust", id(2), id(2));
    let report = w.run_as(Principal::Agent, &line).unwrap();
    assert_eq!(count(row(&report, &point), "not_judged", "left_out_outside_limits"), 1.);
    let note = string(field(field(row(&report, &point), "points_left_out"), "note"));
    assert!(note.ends_with("by an agent"), "{note}");
}

/// AC-19: the table under a plate lies behind its opposite face. Under a nominal that is one open sheet
/// nothing tells it from a dent.
#[test]
fn a_table_behind_the_part_is_named() {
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
        assert_eq!(verdict(&report, &point), clean(), "{:?}", row(&report, &point));
        // Within 2 mm beside the line through the place.
        let r = row(&report, &point);
        assert_eq!(count(r, "not_judged", "beside_or_behind"), 11.);
        assert!((count(r, "not_judged", "farthest") - 0.019).abs() < 1e-9);
        assert!(words(r).contains("11 points were not judged: they lie beside or behind the part."), "{}", words(r));
        let origin = &list(field(&report, "origins"))[0];
        assert_eq!(
            string(field(origin, "origin")),
            "imported from part.e57, earlier processing unknown, nothing changed since"
        );
        let report = w.run(&format!("{EVALUATE} {point} --actual {}", id(3))).unwrap();
        assert!(words(row(&report, &point)).contains("1 point was not judged: it lies beside or behind"));
        let line = format!("{} {TOLERANCE}", place_on(id(4), put([0.0001, 0.0001, 0.]), up));
        let open = w.create(&line).remove(0);
        let report = w.run(&format!("{EVALUATE} {open} --actual {}", id(2))).unwrap();
        let r = row(&report, &open);
        assert!(count(r, "unclear", "count") >= 11., "{r:?}");
        assert!(words(r).contains("the program cannot tell whether they belong to this face"), "{}", words(r));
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

/// AC-26: a hole that a mesh spans is no measurement: its size could be missed.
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
                let point = w.create(&format!("{} {tolerance}", place(put([x, 0.0001, 0.]), up))).remove(0);
                w.declare(&point, 1e-6);
                for actual in [id(2), made] {
                    let line = format!("{EVALUATE} {point} --actual {actual} --run {actual}");
                    let report = w.run(&line).unwrap();
                    let r = row(&report, &point);
                    assert!(could_miss(r) >= 1e3 * wide || radius < 1., "{wide} {radius}: {r:?}");
                    if radius < 1. && wide > 0.001 {
                        assert_eq!(verdict(&report, &point), said("NONE", "no_match"), "{wide}: {r:?}");
                        assert_eq!((field(r, "value"), field(r, "record")), (&V::Null, &V::Null));
                        assert!(words(r).starts_with("No point in the file is taken for this face"), "{}", words(r));
                    }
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
        let kept = [id(2), guessed].map(|c| filtered(&mut p, c));
        let made = kept.map(|c| meshed(&mut p, c));
        for tolerance in ["--upper 1mm --lower -0.05mm", "--upper 0.05mm --lower -1mm"] {
            let (mut w, point) = world(p.clone(), put, &format!("{tolerance} --search-radius 2mm"));
            let all = [id(2), guessed, kept[0], kept[1], made[0], made[1]];
            // The second tolerance allows the dent.
            if tolerance.contains("lower -1mm") {
                let report = w.run(&format!("{EVALUATE} {point} --actual {}", id(2))).unwrap();
                assert_eq!(verdict(&report, &point), clean(), "{:?}", row(&report, &point));
            } else {
                all_show(&mut w, &point, &all, ONE_MISSING);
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
                all_show(&mut w, &point, &[guessed, made], 2e3 * patch + ONE_MISSING);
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
                all_show(&mut w, &point, &[id(2)], 2e3 * patch);
            }
        }
    }
}

/// AC-30: nothing is said against a face because the other one is off.
#[test]
fn the_other_face_may_be_off() {
    for put in [same, turned] {
        for off in [0.0002, -0.0003] {
            let (points, n, _) = wall(put, 0.003 + off, |_, _| 0.);
            let mut p = Project::default();
            p.elements.insert(id(1), slab(put, 0.003));
            p.elements.insert(id(2), oriented(&points, &n));
            let (mut w, point) = world(p, put, TOLERANCE);
            let report = w.run(&format!("{EVALUATE} {point} --actual {}", id(2))).unwrap();
            assert_eq!(verdict(&report, &point), clean(), "{:?}", row(&report, &point));
        }
    }
}

/// AC-34, AC-35: every command, for a person and for an agent, on a good place, one that is out and one beside a
/// hole: the limits, the comparison and the statement, but no verdict in any result, record, event or label.
#[test]
fn no_word_of_the_program_is_a_verdict() {
    for (out, hole) in [(0., 0.), (0.0003, 0.), (0., 0.0005)] {
        for who in [Principal::Human, Principal::Agent] {
            let (points, n, _) = wall(same, 0.003, |x, y| if x.hypot(y) < 0.003 { out } else { 0. });
            let kept: Vec<usize> = (0..points.len())
                .filter(|&i| points[i][2] < -0.001 || (points[i][0] - 0.0009).hypot(points[i][1]) >= hole)
                .collect();
            let of = |v: &[V3]| kept.iter().map(|&i| v[i]).collect::<Vec<_>>();
            let mut p = Project::default();
            p.elements.insert(id(1), slab(same, 0.003));
            p.elements.insert(id(2), oriented(&of(&points), &of(&n)));
            let line = format!("compare thickness-wall --source {} --max-thickness 5mm --corridor 0.0003", id(2));
            let wall = cli(&mut p, &line).unwrap().0[0];
            let mut w = World::new(p);
            let limits = "--upper 0.0001 --lower -0.0001 --search-radius 0.0015";
            let made = [
                format!("{} {limits}", place([0.0001, 0.0001, 0.], [0., 0., 1.])),
                format!(
                    "compare thickness-create-points --plan plan-1 --field {wall} --lower 0.0029 --upper 0.0031 --at 0,0,{out}"
                ),
            ]
            .map(|line| string(&list(field(&w.run_as(who, &line).unwrap(), "outputs"))[0]).to_owned());
            let report = w.run_as(who, &format!("{EVALUATE} {} --actual {}", made.join(" "), id(2))).unwrap();
            let r = row(&report, &made[0]);
            assert_eq!(verdict(&report, &made[0]).0, if out > 0. { "OUT" } else { "IN" });
            assert_eq!(could_miss(r) >= 1., hole > 0. || out > 0., "{r:?}");
            let text = words(r);
            assert_eq!(text.starts_with("All "), out == 0., "{text}");
            let mut all = format!("{:?}", report);
            w.state.journal.iter().for_each(|e| all.push_str(std::str::from_utf8(e).unwrap()));
            for e in w.state.project.elements.values() {
                if let Element::Record(r) = e {
                    all.push_str(&format!("{:?}", r.value));
                }
            }
            if who == Principal::Human {
                w.replays();
                let made = cli(&mut w.state.project, &format!("compare point-add-label --source {}", made[0]));
                let judged = w.state.project.label(made.unwrap().0[0]).unwrap().judged.unwrap();
                assert_eq!((judged.told.words().as_str(), judged.inside), (text, Some(out == 0.)));
                all.push_str(&format!("{judged:?}"));
            }
            for word in ["CONFORM", "conforms", "passed", "good"] {
                assert!(!all.contains(word), "{word}: {all}");
            }
        }
    }
}

/// AC-33: one triangle of an imported mesh is the wrong way round. Its place has no value, it is said that it was not
/// used, and nothing speaks against the rest of the part.
#[test]
fn one_turned_triangle_costs_only_its_place() {
    let (n, step) = (80u64, 0.00025);
    let at = |i: u64| i as f64 * step;
    let points: Vec<V3> = (0..(n + 1) * (n + 1)).map(|k| turned([at(k % (n + 1)), at(k / (n + 1)), 0.])).collect();
    let mut faces: Vec<[u64; 3]> = (0..n * n)
        .flat_map(|k| {
            let a = k / n * (n + 1) + k % n;
            [[a, a + 1, a + n + 2], [a, a + n + 2, a + n + 1]]
        })
        .collect();
    let whole = faces.clone();
    // The lower triangle of the cell 40, 40.
    faces[2 * (40 * n as usize + 40)].swap(1, 2);
    let mut p = Project::default();
    p.elements.insert(id(1), mesh(Mesh::from_points(FRAME, &points, &whole).unwrap()));
    p.elements.insert(id(2), mesh(Mesh::from_points(FRAME, &points, &faces).unwrap()));
    assert_eq!((p.badly_joined(id(1)), p.badly_joined(id(2))), (0, 4));
    let mut w = World::new(p);
    let mut create = |i: f64, j: f64| {
        let line = place(turned([i * step, j * step, 0.]), turned([0., 0., 1.]));
        w.create(&format!("{line} --upper 0.1mm --lower -0.1mm --search-radius 1.5mm")).remove(0)
    };
    let there = create(40.7, 40.3);
    let rest: Vec<String> = (0..20).map(|k| create(10.3 + 3. * f64::from(k), 20.6)).collect();
    let report = w.run(&format!("{EVALUATE} {there} {} --actual {}", rest.join(" "), id(2))).unwrap();
    assert_eq!(num(field(field(&report, "triangles_not_used"), "count")), 4.);
    assert_eq!(verdict(&report, &there).0, "NONE");
    for point in &rest {
        assert_eq!(verdict(&report, point), clean(), "{:?}", row(&report, point));
    }
}

/// A box between two corners, closed, its faces out of the material.
fn block(low: V3, high: V3) -> (Vec<V3>, Vec<[u64; 3]>) {
    let corner = |i: usize| [0, 1, 2].map(|k| if i >> k & 1 == 0 { low[k] } else { high[k] });
    let quads: [[u64; 4]; 6] = [[1, 3, 7, 5], [0, 4, 6, 2], [2, 6, 7, 3], [0, 1, 5, 4], [4, 5, 7, 6], [0, 2, 3, 1]];
    let faces = quads.iter().flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]);
    ((0..8).map(corner).collect(), faces.collect())
}
/// A nominal of several of them.
fn blocks(put: fn(V3) -> V3, all: &[(V3, V3)]) -> Element {
    let (mut points, mut faces) = (Vec::new(), Vec::new());
    for (low, high) in all {
        let (p, f) = block(*low, *high);
        let first = points.len() as u64;
        faces.extend(f.into_iter().map(|t| t.map(|v| v + first)));
        points.extend(p.into_iter().map(put));
    }
    mesh(Mesh::from_points(FRAME, &points, &faces).unwrap())
}
/// A scan from above with a point every 0.2 mm, `z` high; in millimetres.
fn seen_from_above(put: fn(V3) -> V3, half: i32, z: impl Fn(f64, f64) -> f64) -> Element {
    let rows = (0 - half..=half).flat_map(|i| (0 - half..=half).map(move |j| (0.2 * f64::from(i), 0.2 * f64::from(j))));
    let points: Vec<V3> = rows.map(|(x, y)| put([x, y, z(x, y)].map(|v| v * 1e-3))).collect();
    oriented(&points, &vec![put([0., 0., 1.]); points.len()])
}

/// AC-36: a sheet on a table that is in the nominal too, and a lap joint whose upper sheet ends too early. The
/// limits reach through the sheet, and what lies under it is there and faces the same way. It is not the sheet.
#[test]
fn what_lies_under_a_sheet_is_not_the_sheet() {
    let table = |z: f64| ([-0.02, -0.02, z - 0.005], [0.02, 0.02, z]);
    for put in [same, turned] {
        for (thick, limit, radius) in [(0.5, 0.52, 2.), (0.3, 0.5, 2.), (0.3, 0.5, 4.)] {
            let t = thick * 1e-3;
            let mut p = Project::default();
            p.elements.insert(id(1), blocks(put, &[([-0.008, -0.008, 0. - t], [0.008, 0.008, 0.]), table(0. - t)]));
            let hole = |x: f64, y: f64| if x.hypot(y) < 3. { 0. - thick } else { 0. };
            p.elements.insert(id(2), seen_from_above(put, 40, hole));
            let limits = format!("--upper {limit}mm --lower -{limit}mm --search-radius {radius}mm");
            let (mut w, point) = world(p, put, &limits);
            let report = w.run(&format!("{EVALUATE} {point} --actual {}", id(2))).unwrap();
            let r = row(&report, &point);
            // The hole is 6 mm wide. A search radius of 2 mm sees none of the sheet.
            let size = field(field(r, "statement"), "could_miss");
            assert!(if radius < 3. { size == &V::Null } else { could_miss(r) >= 6. }, "{r:?}");
            assert!(against(r).contains(&"part_thinner_than_limits".to_owned()), "{r:?}");
        }
        // The upper sheet is 0.8 mm thick and should reach x = 3; it ends at 0.
        let sheets =
            [([-0.008, -0.008, -0.0008], [0.003, 0.008, 0.]), ([-0.008, -0.008, -0.0018], [0.008, 0.008, -0.0008])];
        let mut p = Project::default();
        p.elements.insert(id(1), blocks(put, &sheets));
        p.elements.insert(id(2), seen_from_above(put, 40, |x, _| if x <= 0. { 0. } else { -0.8 }));
        let mut w = World::new(p);
        let at = place(put([0.0015, 0., 0.]), put([0., 0., 1.]));
        let point = w.create(&format!("{at} --upper 1mm --lower -1mm --search-radius 2.5mm")).remove(0);
        let report = w.run(&format!("{EVALUATE} {point} --actual {}", id(2))).unwrap();
        // The strip without the upper sheet is 3 mm wide; beyond it the lower sheet is rightly seen.
        assert!(could_miss(row(&report, &point)) >= 3., "{:?}", row(&report, &point));
    }
}

/// AC-41: a sheet scanned from both sides without normals. The program guesses the sides, and the underside, a patch
/// of its own, comes out turned; the value is read all the same. With the nominal the patch is turned back, and a
/// table under it is not touched.
#[test]
fn a_side_that_was_guessed_wrong_costs_no_value() {
    for put in [same, turned] {
        let mut p = Project::default();
        p.elements.insert(id(1), slab(put, 0.003));
        let (mut points, _, _) = wall(put, 0.003, |_, _| 0.);
        let one_side = points.len() / 2;
        // The underside is 0.02 mm lower than it should be.
        for q in &mut points[one_side..] {
            let down = put([0., 0., -0.00002]);
            *q = std::array::from_fn(|k| q[k] + down[k]);
        }
        let table = (0..400).map(|i| put([f64::from(i % 20) * STEP, f64::from(i / 20) * STEP, -0.02]));
        points.extend(table);
        p.elements.insert(id(2), cloud(&points));
        let raw = cli(&mut p, &format!("cloud estimate-normals --cloud {} --k 12", id(2))).unwrap().0[0];
        let up = put([0., 0., 1.]);
        let axis = (0..3).max_by(|a, b| up[*a].abs().total_cmp(&up[*b].abs())).unwrap();
        let axis = ["x", "y", "z"][axis];
        let line = format!("cloud orient-normals --cloud {raw} --mode propagate --axis {axis}");
        let guessed = cli(&mut p, &line).unwrap().0[0];
        let (voted, report) = cli(&mut p, &format!("{line} --nominal {}", id(1))).unwrap();
        let vote = field(&report, "nominal_vote");
        let n = |k: &str| num(field(vote, k));
        assert_eq!((n("side_not_known"), n("not_near_the_nominal")), (0., 1.), "{vote:?}");
        let facing = |p: &Project, c: Uuid, i: usize| {
            let v = p.cloud(c).unwrap().data.attributes().normal_at(i as u64).unwrap();
            (0..3).map(|k| v[k] * up[k]).sum::<f64>()
        };
        assert!(facing(&p, voted[0], 40) > 0.9 && facing(&p, voted[0], one_side + 40) < -0.9);
        let at = [2 * one_side + 10].map(|i| facing(&p, voted[0], i) == facing(&p, guessed, i));
        assert_eq!(at, [true], "the table was turned");
        let mut w = World::new(p);
        let under = place(put([0.0001, 0.0001, -0.003]), put([0., 0., -1.]));
        let point = w.create(&format!("{under} --upper 0.05mm --lower -0.05mm --search-radius 1mm")).remove(0);
        for actual in [guessed, voted[0]] {
            let report = w.run(&format!("{EVALUATE} {point} --actual {actual}")).unwrap();
            let value = num(field(row(&report, &point), "value"));
            assert!((value - 0.00002).abs() < 1e-9, "{value}");
        }
        // A measured normal keeps its sign: a surface that faces the other way is not this one.
        let all: Vec<V3> = points.clone();
        let wrong = vec![up; all.len()];
        w.state.project.elements.insert(id(5), oriented(&all, &wrong));
        let report = w.run(&format!("{EVALUATE} {point} --actual {}", id(5))).unwrap();
        assert_eq!(verdict(&report, &point), said("NONE", "no_match"));
    }
}

/// Why the size is not told, by the codes.
fn untold(row: &V) -> Vec<String> {
    let statement = field(row, "statement");
    let codes: Vec<String> =
        list(field(statement, "could_miss_not_told")).iter().map(|c| string(c).to_owned()).collect();
    assert_eq!(codes.is_empty(), field(statement, "could_miss") != &V::Null, "{row:?}");
    assert_eq!(codes.is_empty(), !words(row).contains("cannot be told here, because"), "{row:?}");
    codes
}
/// A bar 16 mm long along y with a cross-section of corners (x, z), counter-clockwise, in millimetres.
fn bar(put: fn(V3) -> V3, section: &[[f64; 2]]) -> Element {
    let n = section.len() as u64;
    let points: Vec<V3> = [-8., 8.]
        .iter()
        .flat_map(|y| section.iter().map(move |[x, z]| put([*x * 1e-3, y * 1e-3, *z * 1e-3])))
        .collect();
    let mut faces: Vec<[u64; 3]> = (1..n - 1).flat_map(|i| [[0, i, i + 1], [n, n + i + 1, n + i]]).collect();
    for i in 0..n {
        let j = (i + 1) % n;
        faces.extend([[i, n + i, n + j], [i, n + j, j]]);
    }
    mesh(Mesh::from_points(FRAME, &points, &faces).unwrap())
}

/// AC-42: the size is told only inside the region that D-130 names. Each condition on its own takes it away and is
/// said, and a part that meets all of them has one.
#[test]
fn every_condition_for_the_size_is_checked() {
    for put in [same, turned] {
        let evaluate = |p: Project, at: V3, n: V3, how: &str| {
            let mut w = World::new(p);
            let point = w.create(&format!("{} {how}", place(put(at), put(n)))).remove(0);
            let report = w.run(&format!("{EVALUATE} {point} --actual {}", id(2))).unwrap();
            row(&report, &point).clone()
        };
        let up = [0., 0., 1.];
        let scanned = |nominal: Element, scan: Element| {
            let mut p = Project::default();
            p.elements.insert(id(1), nominal);
            p.elements.insert(id(2), scan);
            p
        };
        let usual = "--upper 0.1mm --lower -0.1mm --search-radius 2mm";
        let flat_scan = || seen_from_above(put, 30, |_, _| 0.);
        let good = evaluate(scanned(slab(put, 0.002), flat_scan()), [1e-4, 1e-4, 0.], up, usual);
        assert_eq!(untold(&good), Vec::<String>::new());
        assert!((0.28..0.45).contains(&could_miss(&good)), "{good:?}");
        // One open sheet on a table, with a hole of 6 mm: it does not say how thick the part is.
        let hole = seen_from_above(put, 40, |x, y| if x.hypot(y) < 3. { -0.5 } else { 0. });
        let open = mesh(flat(put, |_, _| 0.));
        let wide = "--upper 0.6mm --lower -0.6mm --search-radius 4mm";
        let r = evaluate(scanned(open, hole), [1e-4, 1e-4, 0.], up, wide);
        assert!(untold(&r).contains(&"nominal_not_closed".to_owned()), "{r:?}");
        // Limits that reach through the part.
        let deep = "--upper 0.1mm --lower -2.5mm --search-radius 2mm";
        let r = evaluate(scanned(slab(put, 0.002), flat_scan()), [1e-4, 1e-4, 0.], up, deep);
        assert_eq!(untold(&r), ["part_too_thin"]);
        // Points that scatter as widely as the limits.
        let mut rng = Rng(3);
        let mut scatter = || 0.06 * rng.normal();
        let rows = (0..3721).map(|i| [0.2 * f64::from(i % 61) - 6., 0.2 * f64::from(i / 61) - 6., scatter()]);
        let points: Vec<V3> = rows.map(|q| put(q.map(|x| x * 1e-3))).collect();
        let noisy = oriented(&points, &vec![put(up); points.len()]);
        let r = evaluate(scanned(slab(put, 0.002), noisy), [1e-4, 1e-4, 0.], up, usual);
        assert_eq!(untold(&r), ["noise_too_large"]);
        // Nothing of the face was measured.
        let away = seen_from_above(put, 40, |x, y| if x.hypot(y) < 5. { -1. } else { 0. });
        let r = evaluate(scanned(slab(put, 0.002), away), [1e-4, 1e-4, 0.], up, usual);
        assert_eq!(untold(&r), ["no_point_within_limits"]);
    }
    // Limits along x on a flank of 45 degrees that is 0.13 mm too far out all over: along x that is 0.09 mm.
    let ridge = bar(same, &[[-6., -6.], [6., -6.], [0., 0.]]);
    let s = std::f64::consts::FRAC_1_SQRT_2;
    let flank: Vec<V3> = (0..1600)
        .map(|i| (0.1 * f64::from(i % 40) + 1., 0.2 * f64::from(i / 40) - 4.))
        .map(|(x, y)| [x + 0.13 * s, y, 0.13 * s - x].map(|v| v * 1e-3))
        .collect();
    let mut p = Project::default();
    p.elements.insert(id(1), ridge);
    p.elements.insert(id(2), oriented(&flank, &vec![[s, 0., s]; flank.len()]));
    let at = place([3e-3, 0., -3e-3], [s, 0., s]);
    let mut w = World::new(p);
    for (how, outside) in [("--type normal", true), ("--type axis_x", false)] {
        let limits = "--upper 0.1mm --lower -0.1mm --search-radius 1mm";
        let point = w.create(&format!("{at} {limits} {how}")).remove(0);
        let report = w.run(&format!("{EVALUATE} {point} --actual {}", id(2))).unwrap();
        let r = row(&report, &point);
        let out = num(field(field(field(r, "statement"), "this_face"), "outside_limits"));
        assert_eq!(out > 0., outside, "{r:?}");
        assert_eq!(untold(r).contains(&"not_along_the_normal".to_owned()), !outside, "{r:?}");
    }
}

/// AC-43: a ridge with a flat top of 1 mm and flanks of 55 degrees, and a hole of 2 mm in a flank 4.2 mm beside the
/// place on the top, which is further down than the search radius is wide. The search follows the flank all the way.
#[test]
fn a_steep_flank_is_followed_to_the_search_radius() {
    let slope = 55f64.to_radians().tan();
    let (s, c) = 55f64.to_radians().sin_cos();
    let z = |x: f64| if x.abs() <= 0.5 { 0. } else { (0.5 - x.abs()) * slope };
    let ridge = [[-9., z(9.) - 2.], [9., z(9.) - 2.], [9., z(9.)], [0.5, 0.], [-0.5, 0.], [-9., z(9.)]];
    for (put, side) in [(same as fn(V3) -> V3, 1.), (same, -1.), (turned, 1.)] {
        let hole = side * 4.2;
        let rows = (0..9000).map(|i| (0.12 * f64::from(i % 120) - 7.14, 0.2 * f64::from(i / 120) - 7.4));
        let kept: Vec<(f64, f64)> = rows.filter(|(x, y)| ((x - hole) / c).hypot(*y) > 1.).collect();
        let points: Vec<V3> = kept.iter().map(|(x, y)| put([*x, *y, z(*x)].map(|v| v * 1e-3))).collect();
        let normal = |x: f64| if x.abs() <= 0.5 { [0., 0., 1.] } else { [s * x.signum(), 0., c] };
        let normals: Vec<V3> = kept.iter().map(|(x, _)| put(normal(*x))).collect();
        let mut p = Project::default();
        p.elements.insert(id(1), bar(put, &ridge));
        p.elements.insert(id(2), oriented(&points, &normals));
        let mut w = World::new(p);
        let at = place([0.; 3], put([0., 0., 1.]));
        let how = "--upper 0.1mm --lower -0.1mm --search-radius 5mm --max-angle 60deg";
        let point = w.create(&format!("{at} {how}")).remove(0);
        let report = w.run(&format!("{EVALUATE} {point} --actual {}", id(2))).unwrap();
        let r = row(&report, &point);
        assert!(could_miss(r) >= 2. && could_miss(r) < 2.6, "{r:?}");
    }
}

/// Below the middle of the dome of a CAD body a whole circle of it is equally near, and the search has no answer. A
/// point there, as on the bottom of a deep hole, is told as not judged, and no missed defect gets smaller by it.
#[test]
fn a_point_without_an_answer_is_told_as_not_judged() {
    let top = |x: f64, y: f64| 0.018 - 100. * (x * x + y * y);
    let run = |deep: Option<f64>| {
        let (mut points, mut normals) = (Vec::new(), Vec::new());
        for i in 0..169 {
            let (x, y) = ((f64::from(i % 13) - 6.) * 5e-4, (f64::from(i / 13) - 6.) * 5e-4);
            points.push(match deep {
                Some(z) if i == 84 => [0., 0., z],
                _ => [x, y, top(x, y)],
            });
            let slope = (200. * x, 200. * y);
            let long = 1f64.hypot(slope.0).hypot(slope.1);
            normals.push([slope.0 / long, slope.1 / long, 1. / long]);
        }
        let mut p = Project::default();
        let body = solids::Shape::Dome(8., 18., 0.1, 12.).body(solids::IDENTITY).unwrap().body;
        p.elements.insert(id(1), Element::Cad { body: Box::new(body), frame: FRAME });
        p.elements.insert(id(2), oriented(&points, &normals));
        let (mut w, point) = world(p, |q| if q[2] == 0. { [0., 0., 0.018] } else { q }, TOLERANCE);
        let report = w.run(&format!("{EVALUATE} {point} --actual {}", id(2))).unwrap();
        row(&report, &point).clone()
    };
    let whole = run(None);
    assert_eq!(no_answer(&whole), 0., "{whole:?}");
    assert!(!words(&whole).contains("no answer"), "{}", words(&whole));
    let lost = run(Some(0.012));
    assert_eq!(no_answer(&lost), 1., "{lost:?}");
    let sentence = "1 point was not judged: the search for the nearest point of the nominal had no answer there.";
    assert!(words(&lost).contains(sentence), "{}", words(&lost));
    assert!(against(&lost).contains(&"points_not_judged".to_owned()), "{lost:?}");
    // It does not count with its height, and the values beside it do not stand in for it.
    assert_eq!((field(&lost, "value"), string(field(&lost, "reason"))), (&V::Null, "points_not_judged"), "{lost:?}");
    assert!(!matches!(field(&whole, "value"), V::Null), "{whole:?}");
    let face = field(field(&lost, "statement"), "this_face");
    assert_eq!(count(&lost, "this_face", "outside_limits"), 0., "{lost:?}");
    assert!(num(field(face, "smallest")).abs() < 1e-6 && num(field(face, "largest")).abs() < 1e-6, "{lost:?}");
    // The hole it leaves is 1 mm wide.
    assert!(could_miss(&lost) >= 0.99 && could_miss(&lost) > could_miss(&whole), "{lost:?} {whole:?}");
}

/// The same dome, scanned 1 mm apart around the place and ten times as dense in a patch elsewhere. The point without an
/// answer is 0.3 mm beside the place and every other one at least 0.7 mm, so nobody has judged the place.
#[test]
fn a_dense_patch_elsewhere_does_not_hide_a_point_without_an_answer() {
    let top = |x: f64, y: f64| 0.018 - 100. * (x * x + y * y);
    let run = |patch: bool, lost: bool, beside: bool| {
        let mut flat: Vec<[f64; 2]> = (0..121).map(|i| [f64::from(i % 11) - 5., f64::from(i / 11) - 5.]).collect();
        flat.retain(|q| *q != [0., 0.]);
        if beside {
            // Nearer to the place than the lost one, but that is still within one spacing.
            flat.push([0.55, 0.]);
        }
        if patch {
            flat.extend((0..441).map(|i| [4.05 + 0.1 * f64::from(i % 21), 0.1 * f64::from(i / 21) - 1.]));
        }
        let mut points: Vec<V3> = flat.iter().map(|q| q.map(|x| x * 1e-3)).map(|[x, y]| [x, y, top(x, y)]).collect();
        let mut normals: Vec<V3> = Vec::new();
        for [x, y, _] in &points {
            let long = 1f64.hypot(200. * x).hypot(200. * y);
            normals.push([200. * x / long, 200. * y / long, 1. / long]);
        }
        if lost {
            points.push([0., 0., 0.012]);
            normals.push([0., 0., 1.]);
        }
        let mut p = Project::default();
        let body = solids::Shape::Dome(8., 18., 0.1, 12.).body(solids::IDENTITY).unwrap().body;
        p.elements.insert(id(1), Element::Cad { body: Box::new(body), frame: FRAME });
        p.elements.insert(id(2), oriented(&points, &normals));
        let mut w = World::new(p);
        let at = place([0.0003, 0., top(0.0003, 0.)], [0., 0., 1.]);
        let point = w.create(&format!("{at} --upper 0.1mm --lower -0.1mm --search-radius 3mm")).remove(0);
        let report = w.run(&format!("{EVALUATE} {point} --actual {}", id(2))).unwrap();
        row(&report, &point).clone()
    };
    for patch in [false, true] {
        assert_ne!(field(&run(patch, false, false), "value"), &V::Null, "{patch}");
        for beside in [false, true] {
            let r = run(patch, true, beside);
            let got = (field(&r, "value"), string(field(&r, "reason")));
            assert_eq!(got, (&V::Null, "points_not_judged"), "{patch} {beside}: {r:?}");
        }
    }
}

/// A step of 3 mm in a CAD part, scanned from above without any deviation. One row of points lies right beside the
/// riser on the lower face. The search along the riser takes no steps on it, so these points are judged as all others
/// are, and the place on the upper face keeps its right value.
#[test]
fn points_right_beside_a_riser_take_no_value_away() {
    let profile = [[-10., -5.], [10., -5.], [10., 3.], [0., 3.], [0., 0.], [-10., 0.]];
    let mut faces: Vec<Vec<usize>> = vec![(0..6).collect(), (6..12).rev().collect()];
    faces.extend((0..6).map(|k| vec![k, k + 6, (k + 1) % 6 + 6, (k + 1) % 6]));
    for put in [same, turned] {
        let mut corners = Vec::new();
        for y in [-10., 10.] {
            corners.extend(profile.map(|[x, z]: [f64; 2]| put([x * 1e-3, y * 1e-3, z * 1e-3])));
        }
        for beside in [0.1, 0.005, 0.001] {
            let mut p = Project::default();
            p.elements.insert(id(1), Element::Cad { body: Box::new(planar_body(&corners, &faces)), frame: FRAME });
            let mut points = Vec::new();
            for i in -14..14 {
                for j in -14..14 {
                    let (x, y) = (0.25 * f64::from(i + 1) - beside, 0.25 * f64::from(j) + 0.03);
                    points.push(put([x * 1e-3, y * 1e-3, if x > 0. { 0.003 } else { 0. }]));
                }
            }
            p.elements.insert(id(2), oriented(&points, &vec![put([0., 0., 1.]); points.len()]));
            let mut w = World::new(p);
            for from_edge in [0.0003, 0.0006] {
                let at = place(put([from_edge, 0., 0.003]), put([0., 0., 1.]));
                let point = w.create(&format!("{at} --upper 0.1mm --lower -0.1mm --search-radius 3.2mm")).remove(0);
                let report = w.run(&format!("{EVALUATE} {point} --actual {}", id(2))).unwrap();
                let r = row(&report, &point);
                assert!(num(field(r, "value")).abs() < 1e-8, "{beside}: {r:?}");
                assert_eq!(count(r, "unclear", "count") + no_answer(r), 0., "{beside}: {r:?}");
                assert_eq!(against(r), Vec::<String>::new(), "{beside}");
            }
        }
    }
}
