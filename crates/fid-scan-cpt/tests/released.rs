//! The program decides no place of a scan (SCAN.CMP.CPT REQ-023): whatever is measured, the answer is a
//! value, its limits, whether it lies within them and what speaks against it, but never `CONFORMS` or
//! `NONCONFORMS`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#[path = "../../fid-scan-cmd/tests/synth/mod.rs"]
mod synth;
mod world;
use fid_canon::{to_canonical_bytes, CValue as V};
use fid_geo_types::Mesh;
use fid_io_reg::Principal;
use fid_scan_cmd::{Element, Project};
use fid_scan_cpt::command_defs;
use std::path::Path;
use synth::*;
use world::*;

const STEP: f64 = 0.0002;
/// A plate of 12 mm and 3 mm thickness, scanned from both sides; the middle of the top is `out` off.
fn plate_scan(p: &mut Project, out: f64) {
    plate_with(p, out, 0.);
}
/// The same with a hole of radius `hole` in the scan of the top, 0.9 mm beside the middle.
fn plate_with(p: &mut Project, out: f64, hole: f64) {
    let n = 60i64;
    let (mut points, mut normals) = (Vec::new(), Vec::new());
    for (z, up) in [(0., 1.), (-0.003, -1.)] {
        for (i, j) in (-n / 2..=n / 2).flat_map(|i| (-n / 2..=n / 2).map(move |j| (i, j))) {
            let (x, y) = (i as f64 * STEP, j as f64 * STEP);
            if up > 0. && (x - 0.0009).hypot(y) < hole {
                continue;
            }
            points.push([x, y, z + if up > 0. && x.hypot(y) < 0.003 { out } else { 0. }]);
            normals.push([0., 0., up]);
        }
    }
    let corners: Vec<V3> = (0..8)
        .map(|i| {
            let s = |bit: usize| if i & bit == 0 { -0.006 } else { 0.006 };
            [s(1), s(2), if i & 4 == 0 { -0.003 } else { 0. }]
        })
        .collect();
    let quads: [[u64; 4]; 6] = [[1, 3, 7, 5], [0, 4, 6, 2], [2, 6, 7, 3], [0, 1, 5, 4], [4, 5, 7, 6], [0, 2, 3, 1]];
    let faces: Vec<[u64; 3]> = quads.iter().flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).collect();
    p.elements.insert(id(1), mesh(Mesh::from_points(FRAME, &corners, &faces).unwrap()));
    p.elements.insert(id(2), oriented(&points, &normals));
}

/// What the state holds and says, as text.
fn everything(w: &World, who: Principal, report: &V) -> String {
    let mut all = String::from_utf8(to_canonical_bytes(report).unwrap()).unwrap();
    w.state.journal.iter().for_each(|e| all.push_str(std::str::from_utf8(e).unwrap()));
    for row in list(field(report, "points")) {
        let run = fid_gdt::chars::record::RunId::parse(string(field(report, "run"))).unwrap();
        let id = fid_gdt::chars::dprof::CharId::parse(string(field(row, "char"))).unwrap();
        if let Ok(r) = w.state.results.get(who, &run, &id) {
            all.push_str(std::str::from_utf8(r.canonical_json()).unwrap());
        }
    }
    for e in w.state.project.elements.values() {
        if let Element::Record(r) = e {
            all.push_str(std::str::from_utf8(&to_canonical_bytes(&r.value).unwrap()).unwrap());
        }
    }
    all
}

/// Every command of comparison points, on good and bad places, for a person and for an agent.
#[test]
fn no_command_decides_a_place_of_a_scan() {
    let mut seen = std::collections::BTreeSet::new();
    let mut run = |w: &mut World, who: Principal, line: &str| {
        seen.insert(line.split_whitespace().nth(1).unwrap().replace('-', "_"));
        w.run_as(who, line).unwrap()
    };
    // What the rules behind the switch would say, so that this test looks at places that they decide.
    let mut behind = Vec::new();
    for out in [0., 0.0003] {
        for who in [Principal::Human, Principal::Agent] {
            let mut p = Project::default();
            plate_scan(&mut p, out);
            let made =
                cli(&mut p, &format!("mesh polygonize-cloud --cloud {} --resolution 0.4mm --max-gap 1mm", id(2)));
            let made = made.unwrap().0[0];
            let line = format!("compare thickness-wall --source {} --max-thickness 5mm --corridor 0.0003", id(2));
            let wall = cli(&mut p, &line).unwrap().0[0];
            p.elements.insert(id(11), Element::Cad { body: Box::new(plate_body()), frame: FRAME });
            p.elements.insert(id(12), mesh(edge_fixture("edge_plate_trimmed")));
            let line = "compare edge-trim --face top --edges e2 --spacing 10mm --search 3mm \
                        --method mesh_free_boundary";
            let edge = cli(&mut p, &format!("{line} --nominal {} --actual {}", id(11), id(12))).unwrap().0[0];
            let mut against = Vec::new();
            for release in [true, false] {
                let mut w = if release { World::released(p.clone()) } else { World::new(p.clone()) };
                let mut points = Vec::new();
                let limits = "--upper 0.0001 --lower=-0.0001".replace('=', " ");
                for line in [
                    format!("{} {limits} --search-radius 0.0015 {RULE}", place([0.0001, 0.0001, 0.], [0., 0., 1.])),
                    format!(
                        "compare thickness-create-points --plan plan-1 --field {wall} {RULE} --lower 0.0029 \
                         --upper 0.0031 --at 0,0,{out}"
                    ),
                    format!(
                        "compare edge-create-points --plan plan-1 --edge-comparison {edge} {RULE} --stations 3 \
                         --component normal {limits}"
                    ),
                ] {
                    let made = run(&mut w, who, &line);
                    points.push(string(&list(field(&made, "outputs"))[0]).to_owned());
                }
                points.iter().for_each(|p| w.declare(p, 1e-6));
                for actual in [id(2), made] {
                    let line = format!("{EVALUATE} {} --actual {actual} --run {actual}", points.join(" "));
                    let report = run(&mut w, who, &line);
                    if !release {
                        for (k, p) in points.iter().enumerate() {
                            let said: &Vec<String> = &against[if actual == made { points.len() } else { 0 } + k];
                            let reason = verdict(&report, p).1;
                            assert!(reason.is_none_or(|r| said.contains(&r)), "{said:?}");
                        }
                        behind.extend(points.iter().map(|p| verdict(&report, p).0));
                        continue;
                    }
                    let all = everything(&w, who, &report);
                    assert!(!all.contains("CONFORMS"), "{all}");
                    for (k, p) in points.iter().enumerate() {
                        let r = row(&report, p);
                        // What the rules hold against the place is in the list, and what nobody looked at.
                        let codes = codes(r);
                        against.push(codes.clone());
                        assert_eq!(codes.contains(&"surroundings_not_checked".to_owned()), k > 0, "{codes:?}");
                        assert_eq!(verdict(&report, p), said("NOT_DECIDABLE", "decision_not_released"), "{r:?}");
                        assert!(
                            string(field(r, "help")).starts_with("not decided: decisions on scans are not released")
                        );
                        let compared = field(r, "comparison");
                        let [value, lower, upper] =
                            [field(r, "value"), field(compared, "lower"), field(compared, "upper")].map(num);
                        assert_eq!(field(compared, "inside"), &V::Bool(lower <= value && value <= upper));
                        assert!(string(field(compared, "note")).contains("not a decision"));
                        if k == 0 {
                            assert_eq!(field(compared, "inside"), &V::Bool(out == 0.), "{r:?}");
                            let evidence = field(r, "points_outside");
                            assert_eq!(field(evidence, "gap"), &V::Bool(false));
                            assert_eq!(field(evidence, "side_guessed"), &V::Bool(false));
                        }
                    }
                    if who == Principal::Human {
                        w.replays();
                        // The label carries the comparison and no decision either.
                        let line = format!("compare point-add-label --source {}", points[0]);
                        let label = cli(&mut w.state.project, &line).unwrap().0[0];
                        let judged = w.state.project.label(label).unwrap().judged.unwrap();
                        assert_eq!(judged.decision, "NOT_DECIDABLE");
                        assert_eq!(judged.reason.as_deref(), Some("decision_not_released"));
                        assert_eq!(judged.inside, Some(out == 0.));
                    }
                }
            }
        }
    }
    let commands: std::collections::BTreeSet<String> =
        command_defs().unwrap().iter().map(|d| d.id.as_str().trim_start_matches("compare.").to_owned()).collect();
    assert_eq!(seen, commands);
    for word in ["CONFORMS", "NONCONFORMS"] {
        assert!(behind.iter().filter(|b| *b == word).count() >= 4, "{behind:?}");
    }
}

fn codes(row: &V) -> Vec<String> {
    let one = |v: &V| {
        // The code never stands without its sentence.
        let means = string(field(v, "means"));
        assert!(means.contains(' ') && !means.contains('_') && means != fid_types::UNKNOWN_REASON, "{v:?}");
        string(field(v, "reason")).to_owned()
    };
    list(field(row, "speaks_against")).iter().map(one).collect()
}

/// A hole in the scan beside the place is said with the comparison and at the label, with and without a rule.
#[test]
fn a_gap_beside_the_place_is_said_with_every_answer() {
    for hole in [0.0005, 0.] {
        let mut p = Project::default();
        plate_with(&mut p, 0., hole);
        for rule in [RULE, ""] {
            for release in [true, false] {
                let mut w = if release { World::released(p.clone()) } else { World::new(p.clone()) };
                let line = "--upper 0.0001 --lower -0.0001 --search-radius 0.0015";
                let made = w.create(&format!("{} {line} {rule}", place([0.0001, 0.0001, 0.], [0., 0., 1.])));
                w.declare(&made[0], 1e-6);
                let report = w.run(&format!("{EVALUATE} {} --actual {}", made[0], id(2))).unwrap();
                let r = row(&report, &made[0]);
                let expected: &[&str] = if hole > 0. { &["gap_beside"] } else { &[] };
                assert_eq!(codes(r), expected, "{r:?}");
                assert_eq!(field(field(r, "points_outside"), "gap"), &V::Bool(hole > 0.));
                assert!(release || hole > 0. || rule.is_empty() || verdict(&report, &made[0]).0 == "CONFORMS");
                assert!(!release || !string(field(r, "help")).is_empty());
                let label = cli(&mut w.state.project, &format!("compare point-add-label --source {}", made[0]));
                let judged = w.state.project.label(label.unwrap().0[0]).unwrap().judged.unwrap();
                assert_eq!(judged.against.iter().map(|a| a.reason.as_str()).collect::<Vec<_>>(), expected);
                assert!(judged.against.iter().all(|a| a.help.is_some() && a.means.contains("gap")));
                if release {
                    assert_eq!(judged.inside, Some(true));
                }
                w.replays();
            }
        }
    }
}

/// What was evaluated before decisions are released stays undecided afterwards, until somebody evaluates it
/// again, and a program without decisions takes over none.
#[test]
fn a_release_changes_no_earlier_result() {
    let mut p = Project::default();
    plate_scan(&mut p, 0.);
    let line = format!(
        "{} --upper 0.0001 --lower -0.0001 --search-radius 0.0015 {RULE}",
        place([0.0001, 0.0001, 0.], [0., 0., 1.])
    );
    let evaluate = |w: &mut World, point: &str, name: &str| {
        w.run(&format!("{EVALUATE} {point} --actual {} --run {name}", id(2))).unwrap()
    };
    let (mut before, mut after) = (World::released(p.clone()), World::new(p));
    let point = before.create(&line).remove(0);
    before.declare(&point, 1e-6);
    let undecided = verdict(&evaluate(&mut before, &point, "first"), &point);
    after.declare(&point, 1e-6);
    let env = |w: &World, state: &mut fid_scan_cpt::State, event: &[u8]| {
        let env = fid_scan_cpt::Env {
            table: Some(&w.table),
            register: &w.register,
            statements: &w.statements,
            plans: &w.plans,
            alignment_in_doubt: false,
        };
        state.replay(&env, event)
    };
    let mut state = after.first.clone();
    for event in &before.state.journal {
        assert_eq!(env(&after, &mut state, event), fid_replay::ReplayOutcome::Identical);
    }
    after.state = state;
    assert_eq!(undecided, said("NOT_DECIDABLE", "decision_not_released"));
    assert_eq!(verdict(&evaluate(&mut after, &point, "second"), &point).0, "CONFORMS");
    let decided = after.state.journal.last().unwrap();
    let mut earlier = before.state.clone();
    assert_eq!(env(&before, &mut earlier, decided), fid_replay::ReplayOutcome::NotReplayable);
}

/// Nothing in the program turns the switch: only tests build a state that decides, and the crate of the other
/// scan commands knows no decision.
#[test]
fn only_tests_can_ask_for_an_unreleased_decision() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    let mut folders: Vec<_> = std::fs::read_dir(crates).unwrap().map(|e| e.unwrap().path().join("src")).collect();
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for path in entries.map(|e| e.unwrap().path()) {
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                files.push(path);
            }
        }
    }
    assert!(files.len() > 500);
    let own = crates.join("fid-scan-cpt/src/lib.rs");
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(file == own || !text.contains("with_unreleased_decisions"), "{}", file.display());
        if file == own {
            assert_eq!(text.matches("with_unreleased_decisions").count(), 1);
            assert_eq!(text.matches("decides: ").count(), 3, "the field and the two ways to make a state");
            assert!(text.contains("const DECISIONS_RELEASED: bool = false;"));
        }
        if file.starts_with(crates.join("fid-scan-cmd/src")) {
            // A label repeats what the other crate wrote.
            assert!(file.ends_with("label.rs") || !text.contains("CONFORMS"), "{}", file.display());
        }
    }
    let manifest = std::fs::read_to_string(crates.join("fid-scan-cmd/Cargo.toml")).unwrap();
    assert!(!manifest.contains("fid-kdec") && !manifest.contains("fid-gdt"), "{manifest}");
}
