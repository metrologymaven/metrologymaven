//! 3MF nominals of which an earlier version got the side wrong: right now, and told where an older project has them.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
mod computer;

use computer::{items, text, Computer};
use fid_canon::CValue as V;
use std::path::{Path, PathBuf};

const PROJECT: Option<&str> = Some("root:work/signs");
/// The meshes of the older project.
const POINT: &str = "6e7f711e-480c-51cb-9d47-33e7cfde0d1d";
const LOOSE: &str = "207ffbba-0a7c-563a-a567-4b62ea4cae94";
/// A colour map that the program brings with it.
const MAP: &str = "cmap-5bin.json";
const REVERSED: &str = "every sign of this result is the opposite of";
const INSIDE_OUT: &str = "d52a4d3a-4315-517f-8105-cbfec49ba3a2";

fn fixtures(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures").join(path)
}
fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().map(Result::unwrap) {
        let (from, to) = (entry.path(), to.join(entry.file_name()));
        if from.is_dir() {
            copy(&from, &to);
        } else {
            std::fs::copy(from, to).unwrap();
        }
    }
}
fn opened(name: &str) -> Computer {
    let pc = Computer::new(name);
    let (work, given) = (pc.base.join("work"), pc.base.join("in"));
    pc.approve(&[("work", "export", &work), ("in", "import", &given)]);
    copy(&fixtures("projects/signs/54f4681a3"), &work.join("signs"));
    pc
}
fn of<'a>(v: &'a V, key: &str) -> &'a V {
    let V::Obj(o) = v else { panic!("{v:?}") };
    &o[key]
}
/// The meshes of the project in the order in which they came.
fn meshes(pc: &Computer) -> Vec<String> {
    let list = pc.done(PROJECT, &["project", "list-elements"]).1;
    let rows = items(&list, "elements").iter().filter(|r| text(r, "type") == "geo.mesh");
    rows.map(|r| text(r, "id")).collect()
}
/// The least and the largest deviation in micrometres, and what the report calls attention to.
fn compare(pc: &Computer, actual: &str, nominal: &str, method: &str) -> (f64, f64, String) {
    let on = ["compare", "surface-cad", "--actual", actual, "--nominal", nominal, "--alignment", "none"];
    let how = ["--method", method, "--max-distance", "1mm", "--max-angle", "90deg"];
    let made = pc.done(PROJECT, &[&on[..], &how].concat()).1;
    let report = of(&made, "report");
    let number = |key: &str| if let V::Num(x) = of(report, key) { x * 1e6 } else { f64::NAN };
    assert_eq!(number("valid"), 4e6, "{report:?}");
    let V::Obj(o) = report else { panic!() };
    (number("min"), number("max"), o.get("attention").map_or(String::new(), |a| format!("{a:?}")))
}
/// The comparisons of the project: whether each can be read, and why not.
fn results(pc: &Computer) -> Vec<(String, String)> {
    let list = pc.done(PROJECT, &["project", "list-elements", "--check-scan-results", "true"]).1;
    let rows = items(of(&list, "scan_results"), "results");
    let why = |r: &V| if text(r, "readable") == "yes" { String::new() } else { text(r, "why") };
    rows.iter().map(|r| (text(r, "id"), why(r))).collect()
}
fn near(x: f64, y: f64) -> bool {
    (x - y).abs() < 1e-6
}

#[test]
fn a_wrong_sign_of_an_earlier_version_is_told_and_can_be_put_right() {
    let pc = opened("signs-older");
    let old = results(&pc);
    assert_eq!(old.len(), 2);
    // The one with the block that is inside out keeps its value, and wherever it is shown the sentence is beside it.
    let list = pc.done(PROJECT, &["project", "list-elements", "--check-scan-results", "true"]).1;
    let rows = format!("{:?}", of(&list, "scan_results"));
    assert_eq!(rows.matches(REVERSED).count(), 1, "{rows}");
    let lost: Vec<_> = old.iter().filter(|r| !r.1.is_empty()).collect();
    assert_eq!(lost.len(), 1, "{old:?}");
    assert!(lost[0].1.contains("Run that command again"), "{old:?}");
    let bin = |field: &str| pc.done(PROJECT, &["compare", "surface-bin", "--field", field, "--bands", "0mm"]).1;
    let kept = old.iter().find(|r| r.1.is_empty()).unwrap();
    let bins = bin(&kept.0);
    assert!(!items(&bins, "summary").is_empty() && format!("{bins:?}").contains(REVERSED), "{bins:?}");
    let search = ["compare", "extreme-search", "--field", &kept.0, "--count", "1", "--separation", "3mm"];
    let found = pc.done(PROJECT, &search).1;
    assert!(format!("{found:?}").contains(REVERSED), "{found:?}");
    let extremes = text(&items(&found, "outputs")[0], "element");
    // The colours of such a result can be set as those of any other.
    let colours = |field: &str| pc.done(PROJECT, &["view", "set-colormap", "--field", field, "--spec", MAP]).1;
    let coloured = format!("{:?}", colours(&kept.0));
    assert!(coloured.contains(REVERSED), "{coloured}");
    let labelled = pc.done(PROJECT, &["compare", "point-add-labels-extremes", "--extremes", &extremes]).1;
    assert!(format!("{labelled:?}").contains(REVERSED), "{labelled:?}");
    let made = ["report", "apply-template", "--template", "tmpl:deviation-summary", "--title", "Signs"];
    let report = text(&pc.done(PROJECT, &made).1, "report_id");
    let to = ["--root", "root:work", "--name", "signs.html"];
    pc.done(PROJECT, &[&["report", "export-html", "--resolved", &report], &to[..]].concat());
    let page = std::fs::read_to_string(pc.base.join("work/signs.html")).unwrap();
    assert!(page.contains(REVERSED) && page.contains("be wrong: its reference faces inwards"), "{page}");
    // What the sentence says to do gives the right sign, and nothing is said of that.
    let made = pc.done(PROJECT, &["mesh", "invert-normals", "--mesh", INSIDE_OUT]).1;
    let turned = text(&items(&made, "outputs")[0], "element");
    let (low, high, attention) = compare(&pc, POINT, &turned, "shortest");
    assert!(near(low, -50.) && high < -49. && attention.is_empty(), "{low} {high} {attention}");

    for method in ["shortest", "normal"] {
        let (low, high, attention) = compare(&pc, POINT, LOOSE, method);
        assert!(near(low, -50.) && high < -49. && attention.is_empty(), "{method}: {low} {high} {attention}");
        // The mesh in the project stays as it was imported, and the comparison says what is wrong with it.
        let (low, high, attention) = compare(&pc, POINT, INSIDE_OUT, method);
        assert!(near(high, 50.) && low > 49. && attention.contains("inside out"), "{low} {high} {attention}");
    }
    assert!(results(&pc).iter().all(|r| r.1.is_empty()), "{:?}", results(&pc));
    std::fs::remove_dir_all(&pc.base).unwrap();
}

/// A project of this version, without anything in it.
fn empty(name: &str) -> Computer {
    let pc = opened(name);
    pc.done(None, &["project", "create-project", "--target", "root:work/new", "--label", "new"]);
    std::fs::remove_dir_all(pc.base.join("work/signs")).unwrap();
    std::fs::rename(pc.base.join("work/new"), pc.base.join("work/signs")).unwrap();
    pc
}

/// The mesh that an import made, and what the import said.
fn import(pc: &Computer, name: &str, more: &[&str]) -> (String, String) {
    std::fs::copy(fixtures(&format!("io/mesh/tmf/{name}")), pc.base.join("in").join(name)).unwrap();
    let before = meshes(pc);
    let source = format!("root:in/{name}");
    let made = pc.done(PROJECT, &[&["import", "mesh-3mf", "--source", &source], more].concat()).1;
    let id = meshes(pc).into_iter().find(|id| !before.contains(id)).unwrap();
    (id, format!("{:?}", of(&made, "warnings")))
}

/// Taken as a hollow, the same triangles are right: the point lies outside the material. Nobody is told to turn round
/// what somebody decided.
#[test]
fn a_hollow_that_was_imported_as_one_is_not_called_wrong() {
    let pc = empty("signs-hollow");
    let (hollow, _) = import(&pc, "block_inside_out.3mf", &["--flip", "false"]);
    let (point, _) = import(&pc, "point_inside.3mf", &[]);
    let (low, high, attention) = compare(&pc, &point, &hollow, "shortest");
    assert!(near(high, 50.) && low > 49. && attention.is_empty(), "{low} {high} {attention}");
    let list = pc.done(PROJECT, &["project", "list-elements", "--check-scan-results", "true"]).1;
    assert!(!format!("{list:?}").contains(REVERSED), "{list:?}");
    // What is made of it is one too.
    let finer = pc.done(PROJECT, &["mesh", "refine", "--mesh", &hollow, "--max-edge", "30mm"]).1;
    let finer = text(&items(&finer, "outputs")[0], "element");
    let (low, high, attention) = compare(&pc, &point, &finer, "shortest");
    assert!(near(high, 50.) && low > 49. && attention.is_empty(), "{low} {high} {attention}");
    // Together with one of which nobody decided it, nobody has decided it.
    let (loose, _) = import(&pc, "block_loose.3mf", &[]);
    let made = |command: &[&str]| text(&items(&pc.done(PROJECT, command).1, "outputs")[0], "element");
    let inward = made(&["mesh", "invert-normals", "--mesh", &loose]);
    let both = made(&["mesh", "merge-meshes", "--meshes", &hollow, "--meshes", &inward]);
    let (_, _, attention) = compare(&pc, &point, &both, "shortest");
    assert!(attention.contains(REVERSED), "{attention}");
    std::fs::remove_dir_all(&pc.base).unwrap();
}

#[test]
fn both_files_give_the_right_sign_when_they_are_imported_now() {
    let pc = empty("signs-now");
    let (loose, said) = import(&pc, "block_loose.3mf", &[]);
    assert!(!said.contains("mesh_turned"), "{said}");
    let (turned, said) = import(&pc, "block_inside_out.3mf", &[]);
    assert!(said.contains("mesh_turned"), "{said}");
    let (point, _) = import(&pc, "point_inside.3mf", &[]);
    for block in [&loose, &turned] {
        for method in ["shortest", "normal"] {
            let (low, high, attention) = compare(&pc, &point, block, method);
            assert!(near(low, -50.) && high < -49. && attention.is_empty(), "{method}: {low} {high} {attention}");
        }
    }
    std::fs::remove_dir_all(&pc.base).unwrap();
}
