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
    let lost: Vec<_> = old.iter().filter(|r| !r.1.is_empty()).collect();
    assert_eq!(lost.len(), 1, "{old:?}");
    assert!(lost[0].1.contains("Run that command again"), "{old:?}");
    let bin = |field: &str| pc.done(PROJECT, &["compare", "surface-bin", "--field", field, "--bands", "0mm"]).1;
    let kept = old.iter().find(|r| r.1.is_empty()).unwrap();
    assert!(!items(&bin(&kept.0), "summary").is_empty());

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

#[test]
fn both_files_give_the_right_sign_when_they_are_imported_now() {
    let pc = opened("signs-now");
    pc.done(None, &["project", "create-project", "--target", "root:work/new", "--label", "new"]);
    std::fs::remove_dir_all(pc.base.join("work/signs")).unwrap();
    std::fs::rename(pc.base.join("work/new"), pc.base.join("work/signs")).unwrap();
    let import = |name: &str| {
        std::fs::copy(fixtures(&format!("io/mesh/tmf/{name}")), pc.base.join("in").join(name)).unwrap();
        let before = meshes(&pc);
        let made = pc.done(PROJECT, &["import", "mesh-3mf", "--source", &format!("root:in/{name}")]).1;
        let id = meshes(&pc).into_iter().find(|id| !before.contains(id)).unwrap();
        (id, format!("{:?}", of(&made, "warnings")))
    };
    let (loose, said) = import("block_loose.3mf");
    assert!(!said.contains("mesh_turned"), "{said}");
    let (turned, said) = import("block_inside_out.3mf");
    assert!(said.contains("mesh_turned"), "{said}");
    let (point, _) = import("point_inside.3mf");
    for block in [&loose, &turned] {
        for method in ["shortest", "normal"] {
            let (low, high, attention) = compare(&pc, &point, block, method);
            assert!(near(low, -50.) && high < -49. && attention.is_empty(), "{method}: {low} {high} {attention}");
        }
    }
    std::fs::remove_dir_all(&pc.base).unwrap();
}
