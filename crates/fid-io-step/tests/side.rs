//! IO.CAD.STEP.BREP: on which side of a face the material is. The flags of a file can be wrong, and a
//! deviation then has the wrong sign, so the reader looks at the shape and says what it finds.

#![allow(clippy::unwrap_used, clippy::panic)]

#[path = "common/measure.rs"]
mod measure;

use fid_geo_dist::{BodyTarget, Projection, ProjectionOptions, ProjectionTarget};
use fid_geo_types::FrameRef;
use fid_io_reg::{Budget, LimitRequest, Principal};
use fid_io_step::brep::AdjustmentCode;
use fid_io_step::{build_bodies, parse, resolve_header, BrepOptions, HeaderOptions, StepBody};
use std::path::{Path, PathBuf};

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/cad/step/brep")
}

/// The records of a file, each on one line.
fn records(name: &str) -> Vec<String> {
    let text = std::fs::read_to_string(dir().join(name)).unwrap().replace(['\n', '\r'], "");
    text.split(';').map(String::from).collect()
}

fn read(records: &[String]) -> Vec<StepBody> {
    let file = parse(records.join(";\n").as_bytes()).unwrap();
    let header = resolve_header(&file, &HeaderOptions::default()).unwrap();
    let mut budget = Budget::new(Principal::Script, &LimitRequest::default()).unwrap();
    let id = |n: u64| {
        let mut b = [7u8; 16];
        b[..8].copy_from_slice(&n.to_le_bytes());
        b
    };
    build_bodies(&file, &header, &BrepOptions::default(), &id, &mut budget, &|| false).unwrap().bodies
}

fn number(record: &str) -> u64 {
    record.trim().trim_start_matches('#').split('=').next().unwrap().trim().parse().unwrap()
}

/// Turns the last flag of a record.
fn turn(record: &mut String) {
    let at = record.rfind(['T', 'F']).unwrap();
    let other = if record[at..].starts_with('T') { "F" } else { "T" };
    record.replace_range(at..=at, other);
}

fn is_face(r: &str) -> bool {
    r.contains("ADVANCED_FACE")
}
fn is_bound(r: &str) -> bool {
    r.contains("FACE_BOUND") || r.contains("FACE_OUTER_BOUND")
}

fn volume(b: &StepBody) -> f64 {
    let m = measure::measure(&b.body, [0.0; 3]);
    assert!(m.undecided.is_empty(), "{:?}", m.undecided);
    m.volume * 1e9
}

const PARTS: [&str; 3] = ["hand/block_with_hole.stp", "hand/void.stp", "occt/plate_fillet.stp"];

#[test]
fn good_files_have_no_turned_face() {
    let mut names: Vec<PathBuf> = ["hand", "occt", "turned"]
        .iter()
        .flat_map(|d| std::fs::read_dir(dir().join(d)).unwrap())
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "stp"))
        .collect();
    names.sort();
    assert!(names.len() > 70);
    for name in &names {
        for b in read(&records(name.to_str().unwrap())) {
            assert!(b.turned.is_empty(), "{name:?} {:?}", b.turned);
            assert!(!b.adjustments.iter().any(|a| a.code == AdjustmentCode::ShellTurned), "{name:?}");
        }
    }
}

/// Every face turned with its bounds: the same shape inside out. It is turned back and said so.
#[test]
fn a_body_that_is_inside_out_is_turned_and_named() {
    for name in PARTS {
        let good = records(name);
        let mut bad = good.clone();
        bad.iter_mut().filter(|r| is_face(r) || is_bound(r)).for_each(turn);
        let (want, got) = (&read(&good)[0], &read(&bad)[0]);
        assert!(got.turned.is_empty(), "{name} {:?}", got.turned);
        let turned: Vec<_> = got.adjustments.iter().filter(|a| a.code == AdjustmentCode::ShellTurned).collect();
        let faces: f64 = turned.iter().filter_map(|a| a.value).sum();
        assert_eq!(faces, want.body.faces().len() as f64, "{name}");
        assert_eq!(got.extent_m, want.extent_m, "{name}");
        assert!((volume(got) - volume(want)).abs() < 1e-6 * volume(want), "{name}");
    }
}

/// The senses alone, or the bounds alone: what the file means cannot be told.
#[test]
fn flags_that_contradict_each_other_are_named() {
    for name in PARTS {
        for flag in [is_face, is_bound] {
            let mut bad = records(name);
            bad.iter_mut().filter(|r| flag(r)).for_each(turn);
            let got = &read(&bad)[0];
            assert!(!got.turned.is_empty(), "{name}");
        }
    }
}

/// One face against all others, turned in each of the three ways.
#[test]
fn one_turned_face_is_found() {
    for name in PARTS {
        let good = records(name);
        for at in (0..good.len()).filter(|&i| is_face(&good[i])) {
            let mine = |r: &String| {
                is_bound(r)
                    && good[at]
                        .split_once(",(")
                        .unwrap()
                        .1
                        .split_once(')')
                        .unwrap()
                        .0
                        .split(',')
                        .any(|b| b.trim() == format!("#{}", number(r)))
            };
            for (sense, bounds) in [(true, true), (true, false), (false, true)] {
                let mut bad = good.clone();
                if sense {
                    turn(&mut bad[at]);
                }
                if bounds {
                    bad.iter_mut().filter(|r| mine(r)).for_each(turn);
                }
                let got = &read(&bad)[0];
                let face = number(&good[at]);
                assert!(got.turned.contains(&face), "{name} #{face} {sense} {bounds}: {:?}", got.turned);
                assert!(got.turned.len() <= 2, "{name} #{face} {sense} {bounds}: {:?}", got.turned);
            }
        }
    }
}

/// The hole of this block has a radius of 10.00005 mm on its surface and of 10 mm on its edges. That is
/// within the tolerance of the file and not within that of a comparison.
#[test]
fn an_edge_a_little_off_its_surface_is_trimmed_for_a_comparison() {
    let mut file = records("hand/block_with_hole.stp");
    let hole = file.iter_mut().find(|r| r.contains("CYLINDRICAL_SURFACE")).unwrap();
    *hole = hole.replace("10.)", "10.00005)");
    let got = &read(&file)[0];
    assert_eq!(got.blind, []);
    let off = got.adjustments.iter().find(|a| a.code == AdjustmentCode::TrimmedAtTolerance).unwrap();
    assert!((off.value.unwrap() - 5e-8).abs() < 1e-9, "{off:?}");
}

/// Whether a comparison with this body is refused.
fn refused(b: &StepBody) -> bool {
    !(b.turned.is_empty() && b.unsure.is_empty() && b.blind.is_empty() && b.omitted.is_empty())
}

fn all_files() -> Vec<PathBuf> {
    let mut names: Vec<PathBuf> = ["hand", "occt", "turned"]
        .iter()
        .flat_map(|d| std::fs::read_dir(dir().join(d)).unwrap())
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "stp"))
        .collect();
    names.sort();
    names
}

/// Half a ball without a seam: which half is meant cannot be told, and the import says so.
fn told(b: &StepBody) -> bool {
    b.adjustments.iter().any(|a| a.code == AdjustmentCode::SideUnknown)
}

/// What is known of a face on a ball without a seam.
#[test]
fn a_ball_without_a_seam_is_read_when_the_part_is_known() {
    let of = |name: &str| read(&records(&format!("hand/{name}.stp"))).remove(0);
    let ball = |r: f64, z: f64| std::f64::consts::PI * z * z * (3.0 * r - z) / 3.0;
    let pin = std::f64::consts::PI * 100.0 * 20.0;
    for (name, size) in [
        ("dome", pin + ball(10.0, 10.0)),
        ("flat_cap", pin + ball(25.0, 25.0 - 525f64.sqrt())),
        ("half_ball", ball(20.0, 20.0)),
    ] {
        let b = of(name);
        assert!(!refused(&b), "{name}");
        assert_eq!(told(&b), name == "half_ball", "{name}");
        assert!((volume(&b) - size).abs() < 1e-4 * size, "{name}: {} {size}", volume(&b));
    }
    // The larger part could be the smaller one with a wrong flag.
    let knob = of("knob");
    assert_eq!((knob.turned.len(), knob.unsure.len()), (0, 1));
}

/// Open CASCADE 7.8 writes these faces of a torus with their bounds the wrong way round, against all their
/// neighbours: the rest of the torus would be the face. Areas and volumes are its own.
#[test]
fn a_torus_written_against_its_neighbours_is_turned() {
    let text = std::fs::read(dir().join("turned/values.json")).unwrap();
    let fid_canon::CValue::Obj(all) = fid_canon::parse(&text).unwrap() else { panic!() };
    assert_eq!(all.len(), 2);
    for (name, v) in all {
        let fid_canon::CValue::Obj(v) = v else { panic!() };
        let value = |k: &str| match v.iter().find(|(n, _)| n.as_str() == k) {
            Some((_, fid_canon::CValue::Num(x))) => *x,
            other => panic!("{other:?}"),
        };
        let got = read(&records(&format!("turned/{name}.stp")));
        let [b] = got.as_slice() else { panic!("{name}: {}", got.len()) };
        assert!(!refused(b) && !told(b), "{name}: {:?} {:?}", b.turned, b.unsure);
        assert!(b.body.shells().iter().all(|s| s.closed()), "{name}");
        let codes: Vec<_> = b.adjustments.iter().map(|a| a.code).collect();
        assert_eq!(codes, [AdjustmentCode::BoundsTurned], "{name}");
        let m = measure::measure(&b.body, b.body.vertices()[0].point());
        for (got, want) in [(m.area * 1e6, value("area")), (m.volume * 1e9, value("volume"))] {
            assert!((got - want).abs() < 1e-6 * want, "{name}: {got}, not {want}");
        }
    }
}

/// Seven plates of someone else with rounded bosses, holes and pockets (`tools/real-parts/rounded`). Four of
/// them have a round written against its neighbours. The two that are the same body, written in two ways,
/// are the same here.
#[test]
fn rounded_edges_are_read_as_they_are_meant() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/real-parts/rounded");
    let of = |name: &str| {
        let got = read(&records(folder.join(format!("{name}.stp")).to_str().unwrap()));
        assert!(got.len() == 1 && !refused(&got[0]) && !told(&got[0]), "{name}");
        assert!(got[0].body.shells().iter().all(|s| s.closed()), "{name}");
        let turned = got[0].adjustments.iter().filter(|a| a.code == AdjustmentCode::BoundsTurned).count();
        let m = measure::measure(&got[0].body, [0.0; 3]);
        assert!(m.undecided.is_empty(), "{name}");
        (turned, m.area * 1e6, m.volume * 1e9)
    };
    for (name, turned) in [
        ("boss_foot_and_top", 1),
        ("hole_rounded", 1),
        ("pocket_round", 1),
        ("boss_foot_slot", 0),
        ("pocket_square", 0),
    ] {
        assert_eq!(of(name).0, turned, "{name}");
    }
    let (foot, joined) = (of("boss_foot"), of("boss_joined_foot"));
    assert_eq!((foot.0, joined.0), (1, 0));
    assert!((foot.1 - joined.1).abs() < 1e-9 * joined.1 && (foot.2 - joined.2).abs() < 1e-9 * joined.2);
}

/// Most faces of one file that are turned: of a larger part they are spread over all of it.
const MOST_FACES: usize = 16;

/// Which flags of a face are wrong.
#[derive(Debug, Clone, Copy)]
enum Wrong {
    Sense,
    Bounds,
    Both,
}

/// Turns flags of the face at `at`.
fn turn_face(records: &mut [String], at: usize, how: Wrong) {
    if matches!(how, Wrong::Bounds | Wrong::Both) {
        let face = records[at].clone();
        let used: Vec<u64> = face[face.find('(').unwrap()..]
            .split('#')
            .skip(1)
            .filter_map(|n| n.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok())
            .collect();
        records.iter_mut().filter(|r| is_bound(r) && used.contains(&number(r))).for_each(turn);
    }
    if matches!(how, Wrong::Sense | Wrong::Both) {
        turn(&mut records[at]);
    }
}

fn same_extent(a: &StepBody, b: &StepBody) -> bool {
    let near = |x: [f64; 3], y: [f64; 3]| x.iter().zip(y).all(|(x, y)| (x - y).abs() < 1e-8);
    match (a.extent_m, b.extent_m) {
        (Some(a), Some(b)) => near(a.0, b.0) && near(a.1, b.1),
        (a, b) => a.is_none() && b.is_none(),
    }
}

/// Turns the faces of a file, one after the other. Returns the number of faces, that of the refused files, and
/// those that are neither refused, nor right, nor named as unknown.
fn turned_one_by_one(path: &Path, how: Wrong) -> (usize, usize, Vec<String>) {
    let (mut wrong, mut flags, mut refusals) = (Vec::new(), 0, 0);
    let name = path.file_name().unwrap().to_str().unwrap().to_string();
    let records = records(path.to_str().unwrap());
    let want = read(&records);
    if want.iter().any(|b| refused(b) || !b.body.shells().iter().all(|s| s.closed())) {
        return (0, 0, wrong);
    }
    let sizes: Vec<f64> = want.iter().map(volume).collect();
    let faces: Vec<usize> = (0..records.len()).filter(|&i| is_face(&records[i])).collect();
    for &at in faces.iter().step_by(faces.len().div_ceil(MOST_FACES).max(1)) {
        let mut bad = records.clone();
        turn_face(&mut bad, at, how);
        let got = read(&bad);
        assert_eq!(got.len(), want.len(), "{name}");
        flags += 1;
        if got.iter().any(refused) {
            refusals += 1;
            continue;
        }
        for ((g, w), good) in got.iter().zip(&sizes).zip(&want) {
            if !got.iter().any(told) && !same_extent(g, good) {
                wrong.push(format!("{name} #{} {how:?}: extent {:?}", number(&records[at]), g.extent_m));
            }
            let g = volume(g);
            if (g - w).abs() > 1e-6 * w.abs() && !got.iter().any(told) {
                wrong.push(format!("{name} #{} {how:?}: {g} mm3, not {w}", number(&records[at])));
            }
        }
    }
    (flags, refusals, wrong)
}

/// Faces of every body with one wrong flag, one after the other: the body is refused, or it is the right one.
#[test]
fn one_wrong_flag_never_gives_a_wrong_body_in_silence() {
    // A name with `__` is one of the same parts in another dialect.
    let files: Vec<PathBuf> =
        all_files().into_iter().filter(|p| !p.file_name().unwrap().to_str().unwrap().contains("__")).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let work = || {
        let mut seen = (0, 0, Vec::new());
        while let Some(path) = files.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
            for how in [Wrong::Sense, Wrong::Bounds, Wrong::Both] {
                let (flags, refusals, wrong) = turned_one_by_one(path, how);
                seen = (seen.0 + flags, seen.1 + refusals, [seen.2, wrong].concat());
            }
        }
        seen
    };
    let all: Vec<_> = std::thread::scope(|s| {
        let running: Vec<_> = (0..4).map(|_| s.spawn(work)).collect();
        running.into_iter().map(|t| t.join().unwrap()).collect()
    });
    let wrong: Vec<String> = all.iter().flat_map(|a| a.2.clone()).collect();
    let (flags, refusals): (usize, usize) = (all.iter().map(|a| a.0).sum(), all.iter().map(|a| a.1).sum());
    assert!(wrong.is_empty(), "{} of {flags}:\n{}", wrong.len(), wrong.join("\n"));
    assert!(refusals > 100, "{refusals} of {flags}");
}

/// The points of `cut/values.json` whose side the body tells otherwise than the program that made it.
fn wrong_signs(b: &StepBody, points: &[Vec<f64>]) -> usize {
    let target = BodyTarget::new(&b.body, FrameRef::from_bytes([3; 16])).unwrap();
    let all = ProjectionOptions { max_distance: None, subset: None, direction: None };
    let wrong = |p: &&Vec<f64>| {
        let Projection::Hit(h) = target.project([p[0], p[1], p[2]].map(|x| x * 1e-3), &all).unwrap() else { panic!() };
        let d: Option<f64> = h.signed_distance.into();
        d.is_none_or(|d| (d - p[3] * 1e-3).abs() > 1e-8)
    };
    points.iter().filter(wrong).count()
}

/// AC-11 on parts of which the other half would be a sound solid too. A wrong flag must not give that one.
#[test]
fn a_ball_that_is_cut_never_becomes_the_other_part() {
    let text = std::fs::read(dir().join("cut/values.json")).unwrap();
    let fid_canon::CValue::Obj(all) = fid_canon::parse(&text).unwrap() else { panic!() };
    assert_eq!(all.len(), 7);
    let mut refusals = 0;
    for (name, points) in &all {
        let numbers = |v: &fid_canon::CValue| match v {
            fid_canon::CValue::Num(x) => *x,
            fid_canon::CValue::I64(x) => *x as f64,
            other => panic!("{other:?}"),
        };
        let fid_canon::CValue::Arr(points) = points else { panic!() };
        let list = |v: &fid_canon::CValue| match v {
            fid_canon::CValue::Arr(p) => p.iter().map(numbers).collect(),
            other => panic!("{other:?}"),
        };
        let points: Vec<Vec<f64>> = points.iter().map(list).collect();
        let good = records(&format!("cut/{name}.stp"));
        let [want] = &read(&good)[..] else { panic!("{name}") };
        // Nothing says that a knob on a sharp neck is no hollow, and the edges of the others are knives.
        assert_eq!(refused(want), ["knob", "weld_bead", "boss_and_knob", "knife"].contains(&name.as_str()), "{name}");
        assert!(refused(want) || wrong_signs(want, &points) == 0, "{name}");
        // Each face alone, and all of them together: the whole part inside out.
        let faces: Vec<usize> = (0..good.len()).filter(|&i| is_face(&good[i])).collect();
        let sets = faces.iter().map(|&at| vec![at]).chain([faces.clone()]);
        for set in sets {
            let at = set[0];
            for how in [Wrong::Bounds, Wrong::Both] {
                let mut bad = good.clone();
                set.iter().for_each(|&at| turn_face(&mut bad, at, how));
                let [got] = &read(&bad)[..] else { panic!("{name}") };
                if refused(got) {
                    refusals += 1;
                } else {
                    assert!(same_extent(got, want), "{name} #{} of {} {how:?}", number(&good[at]), set.len());
                    assert_eq!(wrong_signs(got, &points), 0, "{name} #{} of {} {how:?}", number(&good[at]), set.len());
                }
            }
        }
    }
    assert!(refusals > 10);
}

/// The program's own fault on one round, and the whole part inside out as well: the bounds of the round are
/// proven wrong, and yet what comes out of turning them shows its inside.
#[test]
fn a_rounded_part_that_is_inside_out_is_refused_or_right() {
    for name in ["turned/boss_rounded.stp", "turned/torus_part_mirrored.stp"] {
        let good = records(name);
        let want = &read(&good)[0];
        assert!(!refused(want));
        let mut bad = good.clone();
        (0..good.len()).filter(|&i| is_face(&good[i])).for_each(|at| turn_face(&mut bad, at, Wrong::Both));
        let got = &read(&bad)[0];
        let (lo, hi) = want.extent_m.unwrap();
        let away = [0, 1, 2].map(|k| hi[k] + 5e-3 + 0.01 * (hi[k] - lo[k]));
        let target = BodyTarget::new(&got.body, FrameRef::from_bytes([3; 16])).unwrap();
        let all = ProjectionOptions { max_distance: None, subset: None, direction: None };
        let outside = match target.project(away, &all) {
            Ok(Projection::Hit(h)) => Option::<f64>::from(h.signed_distance).is_some_and(|d| d > 0.0),
            _ => false,
        };
        assert!(refused(got) || outside && same_extent(got, want), "{name}");
    }
}

/// REQ-015: the program cuts a ball into two faces. With both senses wrong each names the rest of the ball, in
/// which the other one lies.
#[test]
fn two_halves_with_a_wrong_sense_are_refused() {
    for name in ["ball_cap", "ball_half", "cavity"] {
        let good = records(&format!("cut/{name}.stp"));
        let balls: Vec<u64> = good.iter().filter(|r| r.contains("SPHERICAL_SURFACE")).map(|r| number(r)).collect();
        let on_ball = |r: &str| balls.iter().any(|n| r.contains(&format!(",#{n},")));
        let faces: Vec<usize> = (0..good.len()).filter(|&i| is_face(&good[i]) && on_ball(&good[i])).collect();
        assert_eq!(faces.len(), 2, "{name}");
        let mut bad = good.clone();
        faces.iter().for_each(|&at| turn_face(&mut bad, at, Wrong::Sense));
        let [got] = &read(&bad)[..] else { panic!("{name}") };
        assert!(faces.iter().all(|&at| got.turned.contains(&number(&good[at]))), "{name}: {:?}", got.turned);
    }
}

/// Loose faces of one ball that overlap a little where they meet are common, and no fault.
#[test]
fn patches_of_a_ball_that_overlap_a_little_are_none_of_them_turned() {
    let [got] = &read(&records("cut/patches_overlap.stp"))[..] else { panic!() };
    assert_eq!(got.body.faces().len(), 2);
    assert!(!refused(got), "{:?} {:?} {:?}", got.turned, got.unsure, got.blind);
}

/// Edges that lie a micrometre off their faces get their trimming curves anew. Those say as much about seams and
/// folds as any other, so the part is not refused for them.
#[test]
fn a_rounded_part_with_edges_a_little_aside_is_read() {
    let [got] = &read(&records("turned/boss_edges_aside.stp"))[..] else { panic!() };
    assert!(got.adjustments.iter().any(|a| a.code == AdjustmentCode::TrimmedAtTolerance));
    assert!(got.adjustments.iter().any(|a| a.code == AdjustmentCode::BoundsTurned));
    assert!(!refused(got) && !told(got), "{:?} {:?} {:?}", got.turned, got.unsure, got.blind);
    assert!(got.body.shells().iter().all(|s| s.closed()));
}
