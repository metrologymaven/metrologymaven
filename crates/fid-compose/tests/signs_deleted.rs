//! What is said of signs that can be wrong goes with what is deleted, comes back with it, and does not pass to
//! another mesh that gets the same ID.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
mod computer;

use computer::{items, text, Computer};
use fid_canon::CValue as V;
use std::path::{Path, PathBuf};

const PROJECT: Option<&str> = Some("root:work/signs");
/// The meshes of the project of an earlier version (`fixtures/projects/signs`).
const POINT: &str = "6e7f711e-480c-51cb-9d47-33e7cfde0d1d";
const INSIDE_OUT: &str = "d52a4d3a-4315-517f-8105-cbfec49ba3a2";
const SENTENCE: &str = "every sign of this result is the opposite of";

fn fixtures(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures").join(path)
}
fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().map(Result::unwrap) {
        let to = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &to);
        } else {
            std::fs::copy(entry.path(), to).unwrap();
        }
    }
}
/// The older project, or an empty one; none where the program cannot delete elements yet.
fn opened(name: &str, older: bool) -> Option<Computer> {
    let pc = Computer::new(name);
    let force = fid_registry_build::manifest_in_force(fid_registry_build::workspace_catalogue().unwrap()).unwrap();
    let manifest = fid_registry::Manifest::from_json(&force.export().bytes).unwrap();
    manifest.commands.values().find(|d| d.id == "project.delete_element")?;
    let (work, given) = (pc.base.join("work"), pc.base.join("in"));
    pc.approve(&[("work", "export", &work), ("in", "import", &given)]);
    if older {
        copy(&fixtures("projects/signs/54f4681a3"), &work.join("signs"));
    } else {
        pc.done(None, &["project", "create-project", "--target", "root:work/signs", "--label", "signs"]);
    }
    Some(pc)
}
fn of<'a>(v: &'a V, key: &str) -> &'a V {
    let V::Obj(o) = v else { panic!("{key}: {v:?}") };
    o.get(key).unwrap_or_else(|| panic!("{key}: {v:?}"))
}
fn import(pc: &Computer, name: &str, more: &[&str]) -> String {
    std::fs::copy(fixtures(&format!("io/mesh/tmf/{name}")), pc.base.join("in").join(name)).unwrap();
    let meshes = || -> Vec<String> {
        let list = pc.done(PROJECT, &["project", "list-elements"]).1;
        items(&list, "elements").iter().filter(|e| text(e, "type") == "geo.mesh").map(|e| text(e, "id")).collect()
    };
    let before = meshes();
    let source = format!("root:in/{name}");
    pc.done(PROJECT, &[&["import", "mesh-3mf", "--source", &source], more].concat());
    meshes().into_iter().find(|id| !before.contains(id)).unwrap()
}
/// The comparison, its largest deviation in micrometres, and whether the sentence stands beside it.
fn compare(pc: &Computer, actual: &str, nominal: &str) -> (String, f64, bool) {
    let how = ["--alignment", "none", "--method", "shortest", "--max-distance", "1mm", "--max-angle", "90deg"];
    let made =
        pc.done(PROJECT, &[&["compare", "surface-cad", "--actual", actual, "--nominal", nominal], &how[..]].concat()).1;
    let V::Num(max) = of(of(&made, "report"), "max") else { panic!("{made:?}") };
    (text(&items(&made, "outputs")[0], "element"), max * 1e6, format!("{made:?}").contains(SENTENCE))
}
/// Whether the sentence stands beside the bins of a comparison.
fn said(pc: &Computer, field: &str) -> bool {
    let bins = pc.done(PROJECT, &["compare", "surface-bin", "--field", field, "--bands", "0mm"]).1;
    format!("{bins:?}").contains(SENTENCE)
}
fn delete(pc: &Computer, ids: &[&str]) {
    let ids: Vec<&str> = ids.iter().flat_map(|id| ["--ids", id]).collect();
    pc.done(PROJECT, &[&["project", "delete-element"], &ids[..]].concat());
}
fn undo(pc: &Computer, steps: &str) {
    pc.done(PROJECT, &["journal", "undo", "--steps", steps]);
}

#[test]
fn the_sentence_comes_back_with_a_deleted_comparison() {
    let Some(pc) = opened("signs-undone", true) else { return };
    let (field, high, doubt) = compare(&pc, POINT, INSIDE_OUT);
    assert!(high > 49. && doubt && said(&pc, &field));
    delete(&pc, &[&field]);
    undo(&pc, "1");
    assert!(said(&pc, &field));
    // Made again after the deletion it has the same ID, and the sentence too.
    delete(&pc, &[&field]);
    assert_eq!(compare(&pc, POINT, INSIDE_OUT), (field.clone(), high, true));
    assert!(said(&pc, &field));
    std::fs::remove_dir_all(&pc.base).unwrap();
}

/// The same file imported again gives the same ID and, now that an import turns it round, another content.
#[test]
fn another_mesh_with_the_id_of_a_deleted_one_is_looked_at_itself() {
    let Some(pc) = opened("signs-same-id", true) else { return };
    let list = pc.done(PROJECT, &["project", "list-elements", "--check-scan-results", "true"]).1;
    let old: Vec<String> = items(of(&list, "scan_results"), "results").iter().map(|r| text(r, "id")).collect();
    let (field, _, doubt) = compare(&pc, POINT, INSIDE_OUT);
    assert!(doubt);
    let mut gone: Vec<&str> = old.iter().map(String::as_str).filter(|id| *id != field).collect();
    gone.extend([field.as_str(), INSIDE_OUT]);
    delete(&pc, &gone);
    let turned = import(&pc, "block_inside_out.3mf", &[]);
    assert_eq!(turned, INSIDE_OUT, "the case that this test is for");
    let (now, high, doubt) = compare(&pc, POINT, &turned);
    assert!(high < -49. && !doubt && !said(&pc, &now), "{high}");
    // Without the comparison, the import and the deletion, all is as before.
    undo(&pc, "3");
    assert!(said(&pc, &field));
    std::fs::remove_dir_all(&pc.base).unwrap();
}

/// What was decided with `flip` holds for the mesh of that import.
#[test]
fn a_decision_goes_with_the_mesh_that_it_was_made_for() {
    let Some(pc) = opened("signs-decided", false) else { return };
    let hollow = import(&pc, "block_inside_out.3mf", &["--flip", "false"]);
    let point = import(&pc, "point_inside.3mf", &[]);
    let (field, high, doubt) = compare(&pc, &point, &hollow);
    assert!(high > 49. && !doubt);
    delete(&pc, &[&field, &hollow]);
    let turned = import(&pc, "block_inside_out.3mf", &[]);
    assert_eq!(turned, hollow, "the case that this test is for");
    let (_, high, doubt) = compare(&pc, &point, &turned);
    assert!(high < -49. && !doubt, "{high}");
    // Nobody decided anything about it, so turned round it is in doubt.
    let made = pc.done(PROJECT, &["mesh", "invert-normals", "--mesh", &turned]).1;
    let inward = text(&items(&made, "outputs")[0], "element");
    assert!(compare(&pc, &point, &inward).2);
    undo(&pc, "5");
    let (_, high, doubt) = compare(&pc, &point, &hollow);
    assert!(high > 49. && !doubt, "{high}");
    std::fs::remove_dir_all(&pc.base).unwrap();
}
