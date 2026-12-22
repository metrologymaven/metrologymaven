//! `fit.reject_outliers@1` (KRN.OUT.RUN) on a real project, against the sets of points that the independent
//! model in `fixtures/out/make_ransac_fixtures.py` leaves out.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_cli::args::{Args, HandleReader};
use fid_cli::dispatch::Dispatch;
use fid_cli::gate::PreSend;
use fid_cli::{target, ExitCode};
use fid_compose::{workspace_tree, HostConnector, ProjectRef};
use fid_store::OpenMode;
use fid_surface::jobs::{InstantClock, SystemKeySource};
use fid_surface::{Envelope, ErrorCode, Outcome};
use std::path::Path;
use std::time::Duration;

fn s(text: &str) -> CValue {
    CValue::Str(text.to_string())
}

fn nums(v: &[f64]) -> CValue {
    CValue::Arr(v.iter().map(|x| CValue::Num(*x)).collect())
}

fn rows(points: &[[f64; 3]]) -> CValue {
    CValue::Arr(points.iter().map(|p| nums(p)).collect())
}

fn open(base: &Path, mode: OpenMode) -> Track {
    let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", base));
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), mode).unwrap();
    tracker(h.into_transport())
}

fn member(v: &CValue, path: &[&str]) -> CValue {
    path.iter().fold(v.clone(), |v, k| match v {
        CValue::Obj(o) => o.get(*k).cloned().unwrap_or_else(|| panic!("no {k} in {o:?}")),
        _ => panic!("no {k}"),
    })
}

fn numbers(v: &CValue) -> Vec<f64> {
    let one = |v: &CValue| if let CValue::Num(x) = v { *x } else { panic!("{v:?}") };
    if let CValue::Arr(a) = v {
        a.iter().map(one).collect()
    } else {
        vec![one(v)]
    }
}

/// A point set called `name`: its ID.
fn given(t: &mut Track, name: &str, points: &[[f64; 3]]) -> String {
    let envelope = send(t, "geo.create_point_set@1", obj(&[("name", s(name)), ("points", rows(points))]));
    assert_eq!(envelope.outcome, Outcome::Committed, "{name}: {envelope:?}");
    text_at(&envelope.result.unwrap(), &["element"]).unwrap()
}

fn fitted(envelope: Envelope) -> CValue {
    assert_eq!(envelope.outcome, Outcome::Committed, "{envelope:?}");
    envelope.result.unwrap()
}

fn refused(envelope: Envelope) -> (ErrorCode, String) {
    assert_eq!(envelope.outcome, Outcome::Failed, "{envelope:?}");
    let shown = format!("{envelope:?}");
    (envelope.error.unwrap().code, shown)
}

/// `fid fit` and `argv`, on the project in `base`.
fn typed(base: &Path, argv: &[&str]) -> (ExitCode, Envelope) {
    struct NoFiles;
    impl HandleReader for NoFiles {
        fn open(&mut self, _: &str) -> Result<Box<dyn std::io::Read + '_>, String> {
            Err("no files here".to_string())
        }
    }
    let argv: Vec<String> =
        argv.iter().chain(&["--project", "root:work/p", "--json"]).map(|a| (*a).to_string()).collect();
    let tree = workspace_tree().unwrap();
    let mut args = Args { stdin: &mut std::io::empty(), handles: &mut NoFiles };
    let d =
        Dispatch { tree: &tree, version: "0.0.1", args: &mut args, gate: &PreSend, timeout: Duration::from_secs(60) };
    let (mut out, mut err) = (vec![], vec![]);
    let connector =
        Box::new(HostConnector::new(host(plain_host(), PortKind::Cli, roots("work", "export", base))).unwrap());
    let (clock, keys) = (InstantClock::new(), SystemKeySource::new());
    let exit = target::run(d, &argv, None, connector, clock, keys, &mut (), &mut out, &mut err);
    (exit, Envelope::decode(out.strip_suffix(b"\n").unwrap()).unwrap())
}

fn fixture(name: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/out").join(name)).unwrap()
}

/// The lines of `text` that start with `key`, without it.
fn lines<'a>(text: &'a str, key: &str) -> Vec<Vec<&'a str>> {
    text.lines().filter_map(|l| l.strip_prefix(key)?.strip_prefix(' ')).map(|l| l.split(' ').collect()).collect()
}

fn hex(w: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(w, 16).unwrap())
}

fn points(text: &str) -> Vec<[f64; 3]> {
    lines(text, "p").iter().map(|p| [hex(p[0]), hex(p[1]), hex(p[2])]).collect()
}

fn whole(words: &[&str]) -> Vec<f64> {
    words.iter().map(|w| w.parse().unwrap()).collect()
}

fn stored(t: &mut Track, element: &str) -> CValue {
    send(t, "project.show_value@1", obj(&[("id", s(element))])).result.unwrap()
}

/// Every number in `v` at a member `key`, however deep.
fn find(v: &CValue, key: &str) -> Option<CValue> {
    let CValue::Obj(o) = v else { return None };
    o.get(key).cloned().or_else(|| o.values().find_map(|v| find(v, key)))
}

/// AC-1 and AC-3 as typed: the spikes go, the radius is that of the clean points, and one event says so.
#[test]
fn a_cylinder_with_spikes_as_typed() {
    let base = temp_dir("fit-reject");
    let dir = new_project(&base);
    let text = fixture("run-cyl-v1/case.txt");
    let mut t = open(&base, OpenMode::Write);
    let id = given(&mut t, "spikes", &points(&text));
    drop(t);
    let call = |policy: &str, k: &str, max: &str, more: &[&str]| {
        let argv = ["fit", "reject-outliers", "--element", &id, "--name", "f", "--fit", "fit.cylinder.ls", "--policy"];
        typed(&base, &[&argv[..], &[policy, "--k", k, "--max-iterations", max], more].concat())
    };
    let before = journal_headers(&dir).len();
    let (exit, dry) = call("robust_scale", "3", "10", &["--dry-run"]);
    assert_eq!((exit, &dry.outcome), (ExitCode::Success, &Outcome::DryRun), "{dry:?}");
    assert_eq!(journal_headers(&dir).len(), before);

    let rounds = lines(&text, "round");
    let (exit, envelope) = call("robust_scale", "3", "10", &[]);
    assert_eq!((exit, &envelope.outcome), (ExitCode::Success, &Outcome::Committed), "{envelope:?}");
    assert_eq!(journal_headers(&dir).len(), before + 1);
    let result = envelope.result.unwrap();
    let rejection = member(&result, &["rejection"]);
    assert_eq!(member(&rejection, &["stop"]), s("fixed_point"));
    assert_eq!(numbers(&member(&rejection, &["iterations"])), [rounds.len() as f64]);
    let r = numbers(&member(&result, &["feature", "r"]))[0];
    assert!((r - hex(lines(&text, "clean")[0][0])).abs() < 1e-7);
    assert!((r - hex(lines(&text, "final")[0][0])).abs() < 1e-13);
    assert!(numbers(&member(&rejection, &["impact", "before", "feature", "r"]))[0] - r > 1e-6);
    let mut t = open(&base, OpenMode::Write);
    let value = stored(&mut t, &text_at(&result, &["element"]).unwrap());
    assert_eq!(numbers(&find(&value, "excluded").unwrap()), whole(&rounds[rounds.len() - 1]));
    // The result names the points too, and warns: a spike and a defect look the same to a policy.
    assert_eq!(numbers(&member(&rejection, &["excluded"])), whole(&rounds[rounds.len() - 1]));
    assert!(text_at(&rejection, &["warning"]).unwrap().contains("defect"));
    assert_eq!(member(&rejection, &["excluded_cut"]), CValue::Null);
    // Whoever looks at the feature later reads the same.
    assert_eq!(find(&value, "warning"), Some(member(&rejection, &["warning"])));
    assert_eq!(find(&value, "optimum"), Some(s("not proven to be the best one")));
    drop(t);

    let (_, one) = call("robust_scale", "3", "1", &[]);
    let one = one.result.unwrap();
    assert_eq!(member(&one, &["rejection", "stop"]), s("iteration_limit"));
    assert_eq!(numbers(&member(&one, &["rejection", "iterations"])), [1.0]);
    assert_eq!(numbers(&member(&one, &["rejection", "excluded_count"])), [rounds[0].len() as f64]);

    // AC-4.
    let before = journal_headers(&dir).len();
    let (_, failed) = call("robust_scale", "0.5", "10", &["--max-excluded-fraction", "0.25"]);
    let (code, shown) = refused(failed);
    assert!(code == ErrorCode::PreconditionFailed && shown.contains("excessive_exclusion"), "{shown}");
    assert_eq!(journal_headers(&dir).len(), before);
}

/// AC-2 on this machine: a seeded policy leaves out what the model leaves out, and the same call on the
/// project opened anew gives the same bits.
#[test]
fn a_seeded_consensus_is_the_same_again() {
    let base = temp_dir("fit-reject-seed");
    new_project(&base);
    let text = fixture("ransac-contam-v1/cases.txt");
    let mut made = Vec::new();
    let mut t = open(&base, OpenMode::Write);
    for case in text.split("\ncase ").skip(1) {
        let head: Vec<&str> = case.lines().next().unwrap().split(' ').collect();
        let cloud = points(case);
        let id = given(&mut t, head[0], &cloud);
        for kept in lines(case, "kept") {
            let mut more = vec![
                ("element", s(&id)),
                ("name", s("f")),
                ("fit", s(&format!("fit.{}.ls", head[0]))),
                ("policy", s("ransac")),
                ("max_iterations", CValue::Num(5.0)),
                ("max_excluded_fraction", CValue::Num(0.5)),
                ("threshold_m", CValue::Num(hex(head[1]))),
                ("iterations", CValue::Num(head[2].parse().unwrap())),
                ("min_inliers", CValue::Num(100.0)),
                ("seed", CValue::Num(kept[0].parse().unwrap())),
            ];
            if head[0].ends_with('2') {
                more.push(("plane_normal", nums(&[0.0, 0.0, 1.0])));
            }
            let envelope = send(&mut t, "fit.reject_outliers@1", obj(&more));
            let result = fitted(envelope);
            let value = stored(&mut t, &text_at(&result, &["element"]).unwrap());
            let kept = whole(&kept[2..]);
            let out: Vec<f64> = (0..cloud.len()).map(|i| i as f64).filter(|i| !kept.contains(i)).collect();
            assert_eq!(numbers(&find(&value, "excluded").unwrap()), out, "{}", head[0]);
            made.push((more, member(&result, &["digest"])));
        }
    }
    // A form fit without the points that stand out can hide a defect, and the result says so.
    let (mut form, _) = made.iter().find(|(more, _)| more[2].1 == s("fit.plane.ls")).cloned().unwrap();
    form[2].1 = s("fit.plane.mz");
    let form = fitted(send(&mut t, "fit.reject_outliers@1", obj(&form)));
    assert_eq!(numbers(&member(&form, &["rejection", "excluded"])).len(), 100);
    let all = numbers(&member(&form, &["rejection", "excluded_count"]))[0];
    let cut = text_at(&form, &["rejection", "excluded_cut"]).unwrap();
    assert!(all > 100.0 && cut.contains(&format!("first 100 of {all}")), "{cut}");
    assert!(text_at(&form, &["rejection", "warning"]).unwrap().contains("extreme points"), "{form:?}");
    drop(t);
    assert!(made.len() == 10, "{}", made.len());
    let mut t = open(&base, OpenMode::Write);
    for (more, digest) in made {
        assert_eq!(member(&fitted(send(&mut t, "fit.reject_outliers@1", obj(&more))), &["digest"]), digest);
    }
}

/// A dent of 50 um in a face goes with the outliers, and the rest looks good: only the warning tells.
#[test]
fn a_dent_does_not_go_without_a_word() {
    let base = temp_dir("fit-reject-dent");
    new_project(&base);
    let mut t = open(&base, OpenMode::Write);
    let points: Vec<[f64; 3]> = (0..300)
        .map(|i| {
            let k = f64::from(i);
            let dent = if i < 6 { -5e-5 } else { 0.0 };
            let (x, y) =
                if i < 6 { (0.02 + 1e-3 * k, 0.02) } else { ((k * 0.618).fract() * 0.1, (k * 0.414).fract() * 0.1) };
            [x, y, 3e-6 * ((k * 0.732).fract() - 0.5) + dent]
        })
        .collect();
    let id = given(&mut t, "face", &points);
    let call = |k: f64| {
        obj(&[
            ("element", s(&id)),
            ("name", s("f")),
            ("fit", s("fit.plane.ls")),
            ("policy", s("robust_scale")),
            ("k", CValue::Num(k)),
            ("max_iterations", CValue::Num(20.0)),
        ])
    };
    let result = fitted(send(&mut t, "fit.reject_outliers@1", call(5.0)));
    assert_eq!(numbers(&member(&result, &["rejection", "excluded"])), whole(&["0", "1", "2", "3", "4", "5"]));
    assert!(numbers(&member(&result, &["stats", "max"]))[0] < 1e-5);
    assert!(text_at(&result, &["rejection", "warning"]).unwrap().contains("dent"));
    let result = fitted(send(&mut t, "fit.reject_outliers@1", call(1e5)));
    assert_eq!(member(&result, &["rejection", "warning"]), CValue::Null);
}
