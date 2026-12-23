//! IO.CAD.STEP.BREP: on which side of a face the material is. The flags of a file can be wrong, and a
//! deviation then has the wrong sign, so the reader looks at the shape and says what it finds.

#![allow(clippy::unwrap_used, clippy::panic)]

#[path = "common/measure.rs"]
mod measure;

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
    let mut names: Vec<PathBuf> = ["hand", "occt"]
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
