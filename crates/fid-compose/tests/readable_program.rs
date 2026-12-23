//! What a person sees with the real `fid` program: imported results with their file
//! (`CORE.PRJ.TREE.VALUE`), and lengths and angles in the units of the shop floor (`AUTO.CLI.OUT`).
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;
mod computer;

use common::text_at;
use computer::Computer;
use fid_canon::{digest_bytes, to_canonical_bytes, CValue};
use fid_surface::ErrorCode;
use std::path::{Path, PathBuf};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures").join(name)
}

/// `(id, type)` of every element.
fn elements(pc: &Computer) -> Vec<(String, String)> {
    let CValue::Obj(page) = pc.run(&["project", "list-elements"]) else { panic!() };
    let CValue::Arr(rows) = &page["elements"] else { panic!() };
    rows.iter().map(|r| (text_at(r, &["id"]).unwrap(), text_at(r, &["type"]).unwrap())).collect()
}

fn number(v: &CValue, path: &[&str]) -> Option<f64> {
    let found = path.iter().try_fold(v, |v, k| if let CValue::Obj(o) = v { o.get(*k) } else { None });
    if let Some(CValue::Num(x)) = found {
        Some(*x)
    } else {
        None
    }
}

#[test]
fn an_imported_result_is_shown_with_its_value_and_its_file() {
    let pc = Computer::with_project("shown-import");
    std::fs::copy(fixture("io/res/csv/in/user_map.json"), pc.base.join("in/map.json")).unwrap();
    // The third row is no result and is left out.
    let table = "characteristic_id;actual;unit\nC01;0,0100;mm\nC02;none;mm\nC03;12,500;mm\n";
    std::fs::write(pc.base.join("in/cmm.csv"), table).unwrap();
    let import = ["import", "results-csv", "--source", "root:in/cmm.csv", "--map", "root:in/map.json"];
    let more = ["--source-software", "Caliper", "--create-missing=true", "--skip-bad-rows=true"];
    pc.run(&[&import[..], &more].concat());

    let of =
        |ty: &str| -> Vec<String> { elements(&pc).into_iter().filter(|(_, t)| t == ty).map(|(id, _)| id).collect() };
    let results = of("results.transcribed_result");
    assert_eq!(results.len(), 2);
    let shown = pc.run(&["project", "show-value", "--id", &results[1]]);
    let text = |path: &[&str]| text_at(&shown, path);
    assert_eq!(text(&["value", "value", "text"]).as_deref(), Some("12.500"));
    assert_eq!(text(&["value", "value", "unit"]).as_deref(), Some("mm"));
    assert_eq!(text(&["value", "characteristic"]).as_deref(), Some("C03"));
    assert_eq!(text(&["source", "file", "text"]).as_deref(), Some("cmm.csv"));
    assert_eq!(text(&["source", "sha256"]), Some(digest_bytes(table.as_bytes()).to_string()));
    // It is the second reading, and stands in line 4: what is not known is not claimed.
    let (line, reading) = (number(&shown, &["source", "line"]), number(&shown, &["source", "reading"]));
    assert!(matches!((line, reading), (Some(4.0), None) | (None, Some(2.0))), "{line:?} {reading:?}");
    let CValue::Obj(o) = &shown else { panic!() };
    let digest = digest_bytes(&to_canonical_bytes(&o["value"]).unwrap()).to_string();
    assert_eq!(text(&["digest"]), Some(digest));

    let read = pc.read(&["project", "show-value", "--id", &results[0]]);
    assert!(read.contains(r#""value":{"text":"0.0100","unit":"mm"}"#) && read.contains("cmm.csv"), "{read}");
    // The import itself has a file and no line.
    let record = pc.run(&["project", "show-value", "--id", &of("results.transcription_record")[0]]);
    assert_eq!(text_at(&record, &["source", "file", "text"]).as_deref(), Some("cmm.csv"));
    assert_eq!((number(&record, &["source", "line"]), number(&record, &["source", "reading"])), (None, None));
    // An undone import leaves nothing to show.
    pc.run(&["journal", "undo"]);
    assert_eq!(pc.no(&["project", "show-value", "--id", &results[0]]).0, ErrorCode::ValidationError);
}

#[test]
fn a_mesh_is_refused_in_plain_words() {
    let pc = Computer::with_project("shown-mesh");
    std::fs::copy(fixture("io/mesh/tmf/cube_mm.3mf"), pc.base.join("in/cube.3mf")).unwrap();
    pc.run(&["import", "mesh-3mf", "--source", "root:in/cube.3mf"]);
    let (id, _) = elements(&pc).remove(0);
    let (code, message) = pc.no(&["project", "show-value", "--id", &id]);
    assert!(code == ErrorCode::PreconditionFailed && message.contains("a mesh is such a value"), "{message}");
    // Nor is the way it was placed in a frame.
    let frame = ["geo", "create-frame", "--name", "f", "--parent", "world", "--translation", "1 mm,0 mm,0 mm"];
    let frame = text_at(&pc.run(&frame), &["id"]).unwrap();
    let placed = text_at(&pc.run(&["geo", "apply-transform", &id, "--to", &frame]), &["id"]).unwrap();
    assert!(pc.no(&["project", "show-value", "--id", &placed]).1.contains("a mesh cannot be shown"));
}

#[test]
fn a_person_reads_millimetres_and_degrees() {
    let pc = Computer::with_project("shown-units");
    let made = pc.run(&[
        "geo",
        "create-point-set",
        "--name",
        "corners",
        "--coordinates",
        "0 0 0; 50 0 0; 0 50 0; 12.7 1 0.01",
        "--unit",
        "mm",
    ]);
    let id = text_at(&made, &["element"]).unwrap();
    let show = ["project", "show-value", "--id", &id];
    let read = pc.read(&show);
    assert!(
        read.contains(r#""points":["[0, 0, 0] mm","[50, 0, 0] mm","[0, 50, 0] mm","[12.7, 1, 0.01] mm"]"#),
        "{read}"
    );
    let read = pc.read(&[&show[..], &["--si"]].concat());
    assert!(read.contains("[0.0127,0.001,0.00001]"), "{read}");
    // JSON is SI, with the flag or without.
    assert_eq!(pc.run(&show), pc.run(&[&show[..], &["--si"]].concat()));

    let fit = |name: &str| {
        let read = pc.read(&["fit", "ls-plane", "--element", &id, "--name", name]);
        assert!(read.contains(r#""p":"[15.675, 12.75, 0.0025] mm""#) && read.contains(r#""rms":"0.00"#), "{read}");
    };
    fit("a");
    // An angle: between the normals of two planes a quarter turn apart.
    let plane = |name: &str, points: &str| {
        let made = ["geo", "create-point-set", "--name", name, "--unit", "mm", "--coordinates", points];
        let set = text_at(&pc.run(&made), &["element"]).unwrap();
        text_at(&pc.run(&["fit", "ls-plane", "--element", &set, "--name", name]), &["element"]).unwrap()
    };
    let (floor, wall) = (plane("floor", "0 0 0; 9 0 0; 0 9 0; 9 9 0"), plane("wall", "0 0 0; 0 9 0; 0 0 9; 0 9 9"));
    let relate = ["construct", "relate-elements", "--variant", "plane_plane_angle", "--name", "corner"];
    let turned = pc.read(&[&relate[..], &["--inputs", &floor, "--inputs", &wall]].concat());
    assert!(turned.contains(r#""angle":"90 deg""#), "{turned}");
    let near = ["geo", "query-knn", "--element", &id, "--k", "1", "--points", "[\"50mm\", \"3mm\", 0]"];
    assert!(pc.read(&near).contains(r#""distance":"3 mm""#), "{}", pc.read(&near));
    let about = pc.read(&["geo", "describe-element", "--element", &id]);
    assert!(about.contains(r#""max":"[50, 50, 0.01] mm""#), "{about}");
}
