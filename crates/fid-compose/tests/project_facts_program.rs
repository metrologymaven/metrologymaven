//! `CORE.DEP.EDGE`, `CORE.DEP.PROP`, `CORE.REG.QRY`, `HAL.ACQ.SESS.REG`, `TRUST.PROFILE.SELECT`,
//! `TRUST.ESIG.MEANING`, `CORE.BUS.POL.PROJ` and the qualification status with the real `fid`
//! program: every call is a process of its own on a project on disk.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;
mod computer;

use common::text_at;
use computer::Computer;
use fid_canon::CValue;
use fid_surface::ErrorCode;
use std::path::PathBuf;

fn fixture(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures").join(path)
}

fn text(v: &CValue, key: &str) -> String {
    text_at(v, &[key]).unwrap_or_else(|| panic!("{key}: {v:?}"))
}

fn list<'v>(v: &'v CValue, key: &str) -> &'v [CValue] {
    let CValue::Obj(o) = v else { panic!("{v:?}") };
    let Some(CValue::Arr(items)) = o.get(key) else { panic!("{key}: {v:?}") };
    items
}

fn ids(v: &CValue, key: &str) -> Vec<String> {
    let id = |v: &CValue| if let CValue::Str(s) = v { s.clone() } else { panic!("{v:?}") };
    list(v, key).iter().map(id).collect()
}

fn sorted<const N: usize>(ids: [&String; N]) -> Vec<String> {
    let mut ids: Vec<String> = ids.into_iter().cloned().collect();
    ids.sort();
    ids
}

/// CORE.DEP.EDGE AC-1 and AC-4 and CORE.DEP.PROP AC-1 with elements of the program: a point set, the
/// same in another frame and back, a plane through that and a line that two planes make.
#[test]
fn what_is_made_from_an_element_follows_it() {
    let pc = Computer::with_project("dep-program");
    let corners = |name: &str, c: &str| {
        text(&pc.run(&["geo", "create-point-set", "--name", name, "--coordinates", c, "--unit", "mm"]), "element")
    };
    let scan = corners("top", "0 0 0;100 0 0;100 50 0;0 50 0");
    let side = corners("side", "0 0 0;0 50 0;0 50 30;0 0 30");
    let frame = text(
        &pc.run(&["geo", "create-frame", "--name", "part", "--parent", "world", "--translation", "10 mm,0 mm,0 mm"]),
        "id",
    );
    let moved = text(&pc.run(&["geo", "apply-transform", &scan, "--to", "part"]), "id");
    let plane = |element: &str, name: &str| {
        text(&pc.run(&["fit", "ls-plane", "--element", element, "--name", name]), "element")
    };
    let wall = plane(&side, "Wall");
    // A plane is fitted to points in world, so to those that came back from the frame.
    let back = text(&pc.run(&["geo", "apply-transform", &moved, "--to", "world"]), "id");
    let floor = plane(&back, "Floor");

    let of = |element: &str, more: &[&str]| pc.run(&[&["project", "show-dependencies", element], more].concat());
    let direct = of(&moved, &[]);
    assert_eq!(ids(&direct, "dependencies"), sorted([&scan, &frame]));
    assert_eq!(ids(&direct, "dependents"), sorted([&back]));
    let all = of(&floor, &["--transitive"]);
    assert_eq!(ids(&all, "dependencies"), sorted([&scan, &frame, &moved, &back]));
    assert!(ids(&all, "dependents").is_empty());
    assert_eq!(ids(&of(&scan, &["--transitive"]), "dependents"), sorted([&moved, &back, &floor]));
    assert_eq!(ids(&of(&wall, &[]), "dependencies"), sorted([&side]));

    let line = pc.run(&["construct", "intersect-elements", "--inputs", &wall, "--inputs", &floor, "--name", "Edge"]);
    let line = text(&line, "element");
    assert_eq!(ids(&of(&line, &[]), "dependencies"), sorted([&wall, &floor]));
    assert_eq!(ids(&of(&frame, &["--transitive"]), "dependents"), sorted([&moved, &back, &floor, &line]));

    // Something of the project without edges, and something that is not in it.
    let group = text(&pc.run(&["project", "create-group", "--name", "g"]), "group");
    let alone = of(&group, &[]);
    assert!(ids(&alone, "dependencies").is_empty() && ids(&alone, "dependents").is_empty());
    let nowhere = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    assert_eq!(pc.no(&["project", "show-dependencies", nowhere]).0, ErrorCode::ValidationError);

    // The frame moves: all that was made in it is outdated in the same entry, the wall is not.
    let states = || -> std::collections::BTreeMap<String, String> {
        let listed = pc.run(&["project", "list-elements"]);
        list(&listed, "elements").iter().map(|e| (text(e, "id"), text(e, "state"))).collect()
    };
    assert_eq!(states()[&line], "current");
    let entries = pc.entries();
    let set = pc.run(&["geo", "set-transform", "part", "--translation", "20 mm,0 mm,0 mm"]);
    let CValue::Obj(set) = &set else { panic!() };
    assert_eq!(set["marked_outdated"], CValue::Num(4.0));
    assert_eq!(pc.entries(), entries + 1);
    let now = states();
    for outdated in [&moved, &back, &floor, &line] {
        assert_eq!(now[outdated], "outdated", "{outdated}");
    }
    for current in [&scan, &side, &wall] {
        assert_eq!(now[current], "current", "{current}");
    }
    // Nothing is computed from an outdated one.
    pc.no(&["construct", "offset-element", "--inputs", &floor, "--name", "Below", "--distance=-5mm"]);
    // An undo brings the values back, and the edges are those of before.
    pc.run(&["journal", "undo"]);
    assert_eq!(states()[&line], "current");
    assert_eq!(ids(&of(&frame, &["--transitive"]), "dependents"), sorted([&moved, &back, &floor, &line]));
}

/// CORE.DEP.PROP AC-5 and AC-6. The mode `auto` is not one that this program could keep.
#[test]
fn the_recompute_mode_is_only_what_the_program_does() {
    let pc = Computer::with_project("dep-mode");
    let before = pc.entries();
    let set = pc.run(&["project", "set-recompute-mode", "manual"]);
    assert_eq!((text(&set, "mode").as_str(), pc.entries()), ("manual", before + 1));
    assert_eq!(pc.no(&["project", "set-recompute-mode", "sometimes"]).0, ErrorCode::ValidationError);
    let (code, message) = pc.no(&["project", "set-recompute-mode", "auto"]);
    assert!(code == ErrorCode::PreconditionFailed && message.contains("does not recompute"), "{code:?} {message}");
    assert_eq!(pc.entries(), before + 1);
    pc.run(&["journal", "undo"]);
}

/// CORE.REG.QRY AC-4 against its independent fixture, and what is no manifest.
#[test]
fn two_manifests_are_compared() {
    let pc = Computer::with_project("reg-diff");
    for name in ["v1.json", "v2.json"] {
        std::fs::copy(fixture("core/reg/manifest").join(name), pc.base.join("in").join(name)).unwrap();
    }
    std::fs::write(pc.base.join("in/other.json"), "{}").unwrap();
    let expected = std::fs::read(fixture("core/reg/qry/v1_v2.changes.json")).unwrap();
    let ask = |a: &str, b: &str| ["registry", "diff-manifests", "--a", a, "--b", b].map(str::to_string);
    let same = |project: Option<&str>| {
        let args = ask("root:in/v1.json", "root:in/v2.json");
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        assert_eq!(pc.done(project, &args).1, fid_canon::parse(&expected).unwrap());
    };
    same(None);
    for (a, b) in [
        ("root:in/other.json", "root:in/v2.json"),
        ("root:in/v1.json", "root:in/missing.json"),
        ("root:in/../p", "root:in/v2.json"),
        ("/etc/passwd", "root:in/v2.json"),
    ] {
        let args = ask(a, b);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        assert_ne!(pc.refused(None, &args).0, ErrorCode::InternalError, "{a}");
    }
}

/// What a project holds nothing of yet is said so; no answer looks like more than there is.
#[test]
fn an_ordinary_project_says_what_it_has() {
    let pc = Computer::with_project("facts-empty");
    let before = pc.entries();
    let devices = pc.run(&["device", "show-devices"]);
    assert!(list(&devices, "sources").is_empty() && text(&devices, "note").contains("connects to no device"));
    assert!(list(&pc.done(None, &["device", "show-devices"]).1, "sources").is_empty());
    let profile = pc.run(&["sign", "show-profile"]);
    assert_eq!((text(&profile, "name"), text(&profile, "origin")), ("lean".into(), "default".into()));
    let meanings = pc.run(&["sign", "list-meanings"]);
    let codes: Vec<String> = list(&meanings, "meanings").iter().map(|m| text(m, "code")).collect();
    assert_eq!(codes, ["AUTHORED", "REVIEWED", "APPROVED", "RELEASED"]);
    assert_eq!(text(&pc.run(&["validate", "show-record"]), "status"), "NOT_QUALIFIED");
    let no_record = format!("sha256:{}", "0".repeat(64));
    assert_eq!(pc.no(&["validate", "show-record", "--id", &no_record]).0, ErrorCode::NotFound);
    assert!(list(&pc.run(&["request", "list-requests"]), "requests").is_empty());
    let request = "01900000-0000-7000-8000-000000000001";
    assert_eq!(pc.no(&["request", "withdraw-request", "--request", request]).0, ErrorCode::NotFound);
    assert_eq!(pc.entries(), before);
}
